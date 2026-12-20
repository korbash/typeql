//! Read already accepted history through ordinary compiled SQLite projections.
//! There is no supplier, refresh run or materialized current table in this DB.
use super::*;
use rusqlite::Connection;

const STORAGE: &str = r#"
local dwh=tq.namespace("physical")
local U=history.User
local users=U:materialized_as{database="dwh",table="PEOPLE"}
users.id=U.id
users.revision=U.revision
users.V=U.version
users.G=U.batch.generation
users.B=U.batch.id
users.NAME=U.name
dwh.People=users
local H=history.Deal
local t=H:materialized_as{database="dwh",table="EVENTS"}
t.id=H.id
t.revision=H.revision
t.V=H.version
t.G=H.batch.generation
t.B=H.batch.id
t.WHO=H.buyer.id
t.A=H.amount
t.D=H.discount
t.C=H.currency
dwh.Events=t
Deal.buyer_id=Deal.buyer.id
H.delivering_batch=H.batch.id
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
    let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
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
                "id,version,buyer_id,buyer_name,discount,currency",
                "id"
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
            "{source}return identity.Deal:with_namespace(shop:only{{'id'}})"
        )),
    );
    assert_eq!(
        rows(&mut p, &db, "shop.lua", "id", "id"),
        json!([[17], [18], [19], [20], [21]])
    );

    // User 17 and Deal 17 overlap only after dropping nominal identity.
    let count = r#"
local out = tq.Unit:with_namespace(tq.namespace("totals"))
out.facts = tq.one_of{identity.User, identity.Deal}:count()
out.numbers = tq.one_of{history.User.id:image(), history.Deal.id:image()}:count()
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
            past.replace("H.revision:lte(18)", "H.batch.id:lte(3)"),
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
            rows(&mut p, &db, "shop.lua", "id,version,discount", "id"),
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
        .replace("states.BUYER_ID = H.buyer.id",
            "states.BUYER_ID = H.buyer.id\nstates.USER_ID=H.seen.id\nstates.USER_REV=H.seen.revision");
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
return Deal:with_namespace(shop:only{"id","original","latest"})
"#;
    p.write("shop.lua", Some(&format!("{source}\n{report}")));
    assert_eq!(
        rows(&mut p, &db, "shop.lua", "id,original,latest", "id"),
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
local S=H:filter(H.id:eq(17))
local out=S
out.state=S:id()
out.object=S.key:id()
out.raw=S.id:id()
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
local C=Deal:filter(Deal.id:eq(17))
local out=C
out.object=C:id()
return out
"#
        )),
    );
    let current = rows(&mut p, &db, "shop.lua", "object", "object");
    assert_eq!(current.as_array().unwrap().len(), 1);
    assert_eq!(decode(&current[0][0]), object);
}
