//! Read already accepted history through ordinary compiled SQLite projections.
//! There is no supplier, refresh run or materialized current table in this DB.
use super::*;
use rusqlite::Connection;

const STORAGE: &str = r#"
local dwh=tq.namespace("physical")
local U=history.User
local users=U:materialized_as{database="dwh",table="PEOPLE"}
users.id=U.key.id.key[1]
users.revision=U.revision
users.V=U.version
users.G=U.batch.generation
users.B=U.batch.batch_id
users.NAME=U.name
dwh.People=users
local H=history.Deal
local t=H:materialized_as{database="dwh",table="EVENTS"}
t.id=H.key.id.key[1]
t.revision=H.revision
t.V=H.version
t.G=H.batch.generation
t.B=H.batch.batch_id
t.WHO=H.buyer.id.key[1]
t.A=H.amount
t.D=H.discount
t.C=H.currency
dwh.Events=t
Deal.buyer_id=Deal.buyer.id.key[1]
H.delivering_batch=H.batch.batch_id
"#;

fn database() -> Connection {
    let db = crate::connectors::sqlite::fixture_database();
    db.execute_batch(
        "
        ATTACH ':memory:' AS dwh;
        CREATE TABLE dwh.PEOPLE(id INTEGER NOT NULL,revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER,NAME TEXT);
        INSERT INTO dwh.PEOPLE VALUES
            (7,1,1,1,1,'Gone'),(7,2,NULL,1,2,NULL),
            (8,1,1,1,1,'Old'),(8,2,NULL,1,2,NULL),(8,3,1,1,3,'Back'),
            (17,1,1,1,1,'Known'),(31,1,NULL,1,1,NULL);
        CREATE TABLE dwh.EVENTS(id INTEGER NOT NULL,revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER,
                               WHO INTEGER,A INTEGER,D INTEGER,C TEXT);
        INSERT INTO dwh.EVENTS VALUES
            (17,10,1,1,1,7,100,NULL,NULL),
            (17,15,2,1,2,7,100,5,NULL),
            (17,20,NULL,1,3,NULL,NULL,NULL,NULL),
            (17,18,2,1,4,7,100,0,NULL),
            (17,25,1,1,5,7,100,NULL,NULL),
            (18,10,1,1,1,8,90,NULL,NULL),
            (18,20,NULL,1,3,NULL,NULL,NULL,NULL),
            (19,25,3,1,5,8,80,7,'EUR'),
            (20,20,NULL,1,3,NULL,NULL,NULL,NULL),
            (21,25,1,1,5,17,60,NULL,NULL);
    ",
    )
    .unwrap();
    db
}

fn rows(p: &mut Project, db: &Connection, file: &str, columns: &str, order: &str) -> Value {
    let model = accepted(p);
    let request = ExplorerRequest::Compile(request(p, file));
    let ExplorerOutput::Compiled(projection) =
        interrupt::with_engine_work(|| model.explorer(request)).unwrap()
    else {
        panic!("expected SQL for {file}");
    };
    let sql = crate::web::bind_sql(&json!(projection.query), &json!({"lim":"100"})).unwrap();
    let sql = format!("SELECT json_array({columns}) FROM ({sql}) ORDER BY {order}");
    let mut statement = crate::connectors::sqlite::prepare_inline(db, &sql)
        .unwrap_or_else(|e| panic!("{e}\n{sql}"));
    let data = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str(&r.unwrap()).unwrap())
        .collect();
    Value::Array(data)
}

fn fixture() -> String {
    let [schema, ..] = facts();
    let prefix = schema.strip_suffix("return Modern\n").unwrap();
    format!("{prefix}\n{STORAGE}\n")
}

#[test]
fn deleted_states_keep_identity_and_references_but_have_no_live_payload() {
    let mut p = Project::new();
    let db = database();
    let [_, _, states, ..] = facts();
    let source = fixture();
    p.write("shop.lua", Some(&format!("{source}{states}")));
    assert_eq!(
        rows(
            &mut p,
            &db,
            "shop.lua",
            "revision,version,amount,discount,delivering_batch",
            "revision"
        ),
        json!([
            [10, 1, 100, null, 1],
            [15, 2, 100, 5, 2],
            [18, 2, 100, 0, 4],
            [20, null, null, null, 3],
            [25, 1, 100, null, 5]
        ])
    );
    for schema in [
        source.clone(),
        source.replace(
            "V1, V2, V3, DealState(\"deleted\")",
            "DealState(\"deleted\"), V3, V1, V2",
        ),
    ] {
        p.write("shop.lua", Some(&format!("{schema}return Deal")));
        assert_eq!(
            rows(
                &mut p,
                &db,
                "shop.lua",
                "number,version,buyer_id,buyer_name,discount,currency",
                "number"
            ),
            json!([
                [17, 1, 7, null, null, null],
                [19, 3, 8, "Back", 7, "EUR"],
                [21, 1, 17, "Known", null, null]
            ])
        );
    }
    p.write(
        "shop.lua",
        Some(&format!(
            "{source}return identity.Deal:with_namespace(shop:only{{'number'}})"
        )),
    );
    assert_eq!(
        rows(&mut p, &db, "shop.lua", "number", "number"),
        json!([[17], [18], [19], [20], [21]])
    );

    // User 17 and Deal 17 overlap only after dropping nominal identity.
    let count = r#"
local out = tq.Unit:with_namespace(tq.namespace("totals"))
out.facts = tq.one_of{identity.User, identity.Deal}:count()
out.numbers = (history.User.key.id.key[1]:image() | history.Deal.key.id.key[1]:image()):count()
return out
"#;
    p.write("shop.lua", Some(&format!("{source}{count}")));
    assert_eq!(
        rows(&mut p, &db, "shop.lua", "facts,numbers", "1"),
        json!([[9, 8]])
    );
}

#[test]
fn filtered_histories_and_filtered_live_reports_have_different_maxima() {
    let [_, _, _, past, _] = facts();
    let db = database();
    let mut p = Project::new();
    let source = fixture();
    for (view, expected) in [
        (past.to_owned(), json!([[17, 2, 0], [18, 1, null]])),
        (past.replace("lte(18)", "lte(20)"), json!([])),
        (
            past.replace("H.revision:lte(18)", "H.batch.batch_id:lte(3)"),
            json!([]),
        ),
        (
            past.replace("H.revision:lte(18)", "H.version:gte(2)"),
            json!([[17, 2, 0], [19, 3, 7]]),
        ),
        ("return Modern".to_owned(), json!([[19, 3, 7]])),
    ] {
        p.write("shop.lua", Some(&format!("{source}{view}")));
        assert_eq!(
            rows(&mut p, &db, "shop.lua", "number,version,discount", "number"),
            expected,
            "{view}"
        );
    }
}

#[test]
fn state_reference_selects_the_exact_revision_including_for_deleted_users() {
    let [example, _] = refresh();
    let (source, _) = example.split_once("local Deal = shop.Deal").unwrap();
    let source = source
        .replace("V:declare(\"buyer\"", "V:declare('seen', history.User)\n    V:declare(\"buyer\"")
        .replace("states.BUYER_ID = H.buyer.id.key[1]",
            "states.BUYER_ID = H.buyer.id.key[1]\nstates.USER_ID=H.seen.key.id.key[1]\nstates.USER_REV=H.seen.revision");
    let mut p = Project::new();
    p.write(
        "shop.lua",
        Some(&source.replace("states.USER_REV=H.seen.revision", "")),
    );
    rejected(&mut p, "shop.lua", "seen.revision");

    let db = database();
    db.execute_batch(
        "
        CREATE VIEW dwh.USER_HISTORY AS
            SELECT id,revision,V VERSION,G GENERATION,B BATCH_ID,NAME FROM PEOPLE;
        CREATE VIEW dwh.DEAL_HISTORY AS
            SELECT id,revision,V VERSION,G GENERATION,B BATCH_ID,WHO BUYER_ID,
                   WHO USER_ID,CASE WHEN WHO IS NOT NULL THEN 1 END USER_REV,
                   A AMOUNT,CASE WHEN V IS NOT NULL THEN 'paid' END STATUS FROM EVENTS
            WHERE id IN (17,18,20,21);
    ",
    )
    .unwrap();
    let report = r#"
local Deal=shop.Deal
Deal.original=Deal.seen.name
Deal.latest=Deal.buyer.name
return Deal:with_namespace(shop:only{"number","original","latest"})
"#;
    p.write("shop.lua", Some(&format!("{source}\n{report}")));
    assert_eq!(
        rows(&mut p, &db, "shop.lua", "number,original,latest", "number"),
        json!([[17, "Gone", null], [21, "Known", "Known"]])
    );
}

#[test]
fn state_id_keeps_revision_and_key_id_survives_deletion_and_return() {
    let mut p = Project::new();
    let db = database();
    let source = fixture();
    p.write(
        "shop.lua",
        Some(&format!(
            r#"{source}
local S=H:filter(H.key.id.key[1]:eq(17))
local out=S
out.state=S.id
out.object=S.key.id
out.raw=S.key.id.key[1].id
out.rev=S.revision
return out
"#
        )),
    );
    let states = rows(&mut p, &db, "shop.lua", "state,object,raw,rev", "rev");
    let decode = |row: &Value| serde_json::from_str::<Value>(row.as_str().unwrap()).unwrap();
    let object = decode(&states[0][1]);
    assert_eq!(object["key"], json!([17]));
    let revisions = [10, 15, 18, 20, 25];
    assert_eq!(states.as_array().unwrap().len(), revisions.len());
    for (state, revision) in states.as_array().unwrap().iter().zip(revisions) {
        let version = decode(&state[0]);
        assert_eq!(state[3], revision);
        assert_eq!(version["key"], json!([17, revision]));
        assert_eq!(version["type"], decode(&states[0][0])["type"]);
        assert_eq!(decode(&state[1]), object);
        assert_ne!(object["type"], version["type"]);
        assert_eq!(decode(&state[2]), json!({"type":"Number","key":[17]}));
        assert_ne!(object["type"], "Number");
    }
    p.write(
        "shop.lua",
        Some(&format!(
            r#"{source}
local C=Deal:filter(Deal.id.key[1]:eq(17))
local out=C
out.object=C.id
return out
"#
        )),
    );
    let current = rows(&mut p, &db, "shop.lua", "object", "object");
    assert_eq!(current.as_array().unwrap().len(), 1);
    assert_eq!(decode(&current[0][0]), object);
}

#[test]
fn documented_history_keys_keep_component_order_across_states_known_and_current() {
    let [example] = examples(
        include_str!("../../../../../docs/fact-contracts.md"),
        "```lua\n",
    );
    let mut p = Project::new();
    p.write("stock.lua", Some(example));
    accepted(&mut p);
    let db = database();
    db.execute_batch(
        "
        CREATE TABLE dwh.STOCK(SHOP TEXT NOT NULL, SKU INTEGER NOT NULL, revision INTEGER NOT NULL,
            TQ_VERSION INTEGER,TQ_GENERATION TEXT,TQ_BATCH_ID INTEGER,QTY INTEGER);
        INSERT INTO dwh.STOCK VALUES
          ('A',4,1,1,'g',1,5),('B',4,1,1,'g',1,6),('A',4,3,NULL,'g',2,NULL),
          ('A',4,2,1,'g',3,50),('A',7,1,1,'g',1,10);
    ",
    )
    .unwrap();
    let source = example.split_once("return n.Current").unwrap().0.replace(
        r#"H:changes{input = {database = "A.IN", table = "STOCK"}}"#,
        r#"H:materialized_as{database = "dwh", table = "STOCK"}"#,
    )
    .replace(
        "tables.Input = t",
        "t.revision = H.revision
t.TQ_VERSION = H.version
t.TQ_GENERATION = H.batch.generation
t.TQ_BATCH_ID = H.batch.batch_id
t.QTY = H.quantity
tables.Input = t",
    );
    let positional = source
        .replace(
            "tq.product{shop = tq.String, sku = tq.Integer}",
            "tq.product(tq.String, tq.Integer)",
        )
        .replace("H.key.id.key.shop", "H.key.id.key[1]")
        .replace("H.key.id.key.sku", "H.key.id.key[2]");
    for schema in [source, positional] {
        for (domain, expected) in [
            (
                "H",
                json!([
                    ["A", 4, 1],
                    ["A", 4, 2],
                    ["A", 4, 3],
                    ["A", 7, 1],
                    ["B", 4, 1]
                ]),
            ),
            ("n.Known", json!([["A", 4], ["A", 7], ["B", 4]])),
            ("n.Current", json!([["A", 7], ["B", 4]])),
        ] {
            let code = format!("{schema}\nlocal out={domain}:with_namespace(tq.namespace('out'))\nout.identity=out.id\nreturn out");
            p.write("stock.lua", Some(&code));
            let result = rows(&mut p, &db, "stock.lua", "identity", "identity");
            let mut keys: Vec<_> = result
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    let id: Value = serde_json::from_str(row[0].as_str().unwrap()).unwrap();
                    id["key"].clone()
                })
                .collect();
            keys.sort_by_key(Value::to_string);
            assert_eq!(json!(keys), expected, "{domain}");
        }
    }
}

#[test]
fn empty_history_key_never_manufactures_a_current_or_known_fact() {
    let source = r#"
local n=tq.namespace("items")
tq.use(n)
tq.set_default_namespace(n)
local S=tq.history{id=tq.Unit, revision=tq.Integer}
n.States=tq.one_of{S(1),S("deleted")}
local H=n.States
local t=H:materialized_as{database="dwh",table="STREAM"}
t.revision=H.revision
t.V=H.version
t.G=H.batch.generation
t.B=H.batch.batch_id
tq.namespace("tables").Input=t
n.Known=H.key:image()
n.Live=H:current()
"#;
    let mut p = Project::new();
    let db = database();
    db.execute_batch(
        "CREATE TABLE dwh.STREAM(revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER)",
    )
    .unwrap();
    let mut keys = |domain: &str| {
        let code = format!("{source}\nlocal out={domain}:with_namespace(tq.namespace('out'))\nout.identity=out.id\nreturn out");
        p.write("stream.lua", Some(&code));
        let result = rows(&mut p, &db, "stream.lua", "identity", "identity");
        let keys: Vec<_> = result
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let id: Value = serde_json::from_str(row[0].as_str().unwrap()).unwrap();
                id["key"].clone()
            })
            .collect();
        json!(keys)
    };
    assert_eq!(keys("n.Live"), json!([]));
    assert_eq!(keys("n.Known"), json!([]));
    db.execute_batch("INSERT INTO dwh.STREAM VALUES(1,1,'g',1),(3,1,'g',1)")
        .unwrap();
    assert_eq!(keys("H"), json!([[1], [3]]));
    assert_eq!(keys("n.Known"), json!([[]]));
    assert_eq!(keys("n.Live"), json!([[]]));
    db.execute_batch("INSERT INTO dwh.STREAM VALUES(5,NULL,'g',2),(4,1,'g',3)")
        .unwrap();
    assert_eq!(keys("n.Live"), json!([]));
    assert_eq!(keys("n.Known"), json!([[]]));
}

#[test]
fn tuple_history_references_recover_the_selected_state_and_current_independently() {
    let source = r#"
local n=tq.namespace("items")
local db=tq.namespace("physical")
tq.use(n)
tq.set_default_namespace(n)
local A=tq.history{id=tq.product{site=tq.String,seq=tq.Integer},revision=tq.Integer}
local V=A(1)
V:declare("label",tq.String)
n.Items=tq.one_of{V,A("deleted")}
local H=n.Items
local t=H:materialized_as{database="dwh",table="ITEMS"}
t.SITE=H.key.id.key.site
t.SEQ=H.key.id.key.seq
t.revision=H.revision
t.V=H.version
t.G=H.batch.generation
t.B=H.batch.batch_id
t.LABEL=H.label
db.Items=t
n.Known=H.key:image()
n.Live=H:current()

local B=tq.history{id=tq.Integer,revision=tq.Integer}
local W=B(1)
W:declare("seen",n.Items | nil)
W:declare("item",n.Known | nil)
n.Changes=tq.one_of{W,B("deleted")}
local E=n.Changes
local u=E:materialized_as{database="dwh",table="SELECTIONS"}
u.id=E.key.id.key[1]
u.revision=E.revision
u.V=E.version
u.G=E.batch.generation
u.B=E.batch.batch_id
u.SITE=E.seen.key.id.key.site
u.SEQ=E.seen.key.id.key.seq
u.REV=E.seen.revision
u.LATEST_SITE=E.item.id.key.site
u.LATEST_SEQ=E.item.id.key.seq
db.Selections=u
n.Selected=E:current()
local R=n.Selected:with_namespace(tq.namespace("report"))
R.index=n.Selected.id.key[1]
R.previous=n.Selected.seen.label
R.latest=n.Selected.item.label
return R
"#;
    let mut p = Project::new();
    p.write("refs.lua", Some(source));
    let db = database();
    db.execute_batch("
        CREATE TABLE dwh.ITEMS(SITE TEXT NOT NULL,SEQ INTEGER NOT NULL,revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER,LABEL TEXT);
        INSERT INTO dwh.ITEMS VALUES ('A',7,1,1,'g',1,'a1'),('B',7,1,1,'g',1,'b1'),
          ('A',7,2,NULL,'g',2,NULL),('B',7,2,1,'g',2,'b2');
        CREATE TABLE dwh.SELECTIONS(id INTEGER NOT NULL,revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER,SITE TEXT,SEQ INTEGER,REV INTEGER,LATEST_SITE TEXT,LATEST_SEQ INTEGER);
        INSERT INTO dwh.SELECTIONS VALUES(1,1,1,'g',1,'A',7,1,'A',7),(2,1,1,'g',1,'B',7,1,'B',7),
          (3,1,1,'g',1,NULL,NULL,NULL,NULL,NULL);
    ").unwrap();
    assert_eq!(
        rows(
            &mut p,
            &db,
            "refs.lua",
            r#""index",previous,latest"#,
            r#""index""#
        ),
        json!([[1, "a1", null], [2, "b1", "b2"], [3, null, null]])
    );
}

/// A history whose branches are published names and stored by tables of
/// their own: no table stores the whole history, so the demand pass and the
/// planner read each declared branch as its own population.
#[test]
fn published_branches_stored_apart_are_read_as_the_whole_history() {
    let source = r#"
local n=tq.namespace("items")
tq.use(n)
tq.set_default_namespace(n)
local S=tq.history{id=tq.Integer, revision=tq.Integer}
n.Live=S(1)
n.Live:declare("name", tq.String)
-- A published branch enters the history by its name; the local deleted
-- branch names the family.
local gone_state=S("deleted")
n.Routes=tq.one_of{n.Live, gone_state}
local tables=tq.namespace("tables")
local L=n.Live
local live=L:materialized_as{database="dwh",table="LIVE"}
live.id=L.key.id.key[1]
live.revision=L.revision
live.V=L.version
live.G=L.batch.generation
live.B=L.batch.batch_id
live.NAME=L.name
tables.Live=live
local D=gone_state
local gone=D:materialized_as{database="dwh",table="GONE"}
gone.id=D.key.id.key[1]
gone.revision=D.revision
gone.V=D.version
gone.G=D.batch.generation
gone.B=D.batch.batch_id
tables.Gone=gone
local H=n.Routes
local out=H:with_namespace(tq.namespace("out"))
out.number=H.key.id.key[1]
out.rev=H.revision
out.version=H.version
return out
"#;
    let mut p = Project::new();
    let db = database();
    db.execute_batch(
        "
        CREATE TABLE dwh.LIVE(id INTEGER NOT NULL,revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER,NAME TEXT);
        CREATE TABLE dwh.GONE(id INTEGER NOT NULL,revision INTEGER NOT NULL,V INTEGER,G TEXT,B INTEGER);
        INSERT INTO dwh.LIVE VALUES(1,1,1,'g',1,'a'),(2,1,1,'g',1,'b'),(1,3,1,'g',3,'c');
        INSERT INTO dwh.GONE VALUES(1,2,-1,'g',2),(2,2,-1,'g',2);
    ",
    )
    .unwrap();
    p.write("states.lua", Some(source));
    assert_eq!(
        rows(&mut p, &db, "states.lua", "number,rev,version", "number,rev"),
        json!([[1, 1, 1], [1, 2, null], [1, 3, 1], [2, 1, 1], [2, 2, null]])
    );
}
