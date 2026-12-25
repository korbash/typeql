//! Expected objects through deliveries, refresh and ordinary reads (theory
//! §5.1). Every cut is compared with SQL written by hand over the raw
//! documents of the published deliveries, never with a managed table.
use super::{fixture::Run, revisioned::producer, rows, Action, Case};
use rusqlite::{types::Value, Connection};
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use typeql_protocol::refresh::{RefreshPlan, RefreshReceipt};

/// The model of theory §5.1.3 with its inputs and one table per question.
const MODEL: &str = r#"
local h = tq.namespace("history")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local function stored(H, name)
    local t = H:materialized_as{database = "dwh", table = name .. "_HISTORY",
        changes = {input = {database = "raw", table = name}}}
    t.id = H.key.id.key[1]
    t.revision = H.revision
    t.VERSION = H.version
    t.GENERATION = H.batch.generation
    t.BATCH_ID = H.batch.batch_id
    return t
end
local function target(D, name)
    return D:materialized_as{database = "dwh", table = name, refresh = {mode = "incremental"}}
end

local Profile = tq.history{id = tq.Integer, revision = tq.Integer}
local Live, Bad = Profile(1), Profile("error")
Live:declare("name", tq.String)
Bad:declare("reason", tq.String)
h.Users = tq.one_of{Live, Bad, Profile("deleted")}
local users = stored(h.Users, "USERS")
users.NAME = h.Users.name
users.REASON = h.Users.reason
users:with_inverse{Live, Bad}
dwh.USERS_HISTORY = users

shop.User = h.Users:known()
local U = shop.User
shop.Expected = U:filter(U.latest:is())
shop.Current = h.Users:current()
U.profile_code = U:case{
    {U.latest:is(), 0},
    {U.latest.version:is(), -1},
    {U.latest:is(Bad), -2},
    default = U.latest.version,
}
U.profile_name = U:case{{U.latest:is(Live), U.latest.name}}

local Order = tq.history{id = tq.Integer, revision = tq.Integer}
local V1 = Order(1)
V1:declare("buyer", U | nil)
V1:declare("amount", tq.Number)
V1:declare("friend_no", tq.Integer | nil)
h.Deals = tq.one_of{V1, Order("deleted")}
local deals = stored(h.Deals, "DEALS")
deals.BUYER = h.Deals.buyer.id.key[1]
deals.AMOUNT = h.Deals.amount
deals.FRIEND_NO = h.Deals.friend_no
dwh.DEALS_HISTORY = deals

shop.Deal = h.Deals:current()
local D = shop.Deal
shop.WaitingDeals = D:filter(D.buyer.profile_code:eq(0))
U.revenue = D.amount:sum{by = D.buyer}
-- A search by number. It finds a known user and never introduces one.
D.friend = U.id.key[1]:inverse(D.friend_no)

local t = target(D, "DEALS")
t.ID = D.id.key[1]
t.BUYER = D.buyer.id.key[1]
t.AMOUNT = D.amount
t.CODE = D.buyer.profile_code
t.NAME = D.buyer.profile_name
t.REVISION = D.buyer.latest.revision
t.FRIEND = D.friend.id.key[1]
t.FRIEND_CODE = D.friend.profile_code
dwh.DEALS = t

t = target(U, "PEOPLE")
t.ID = U.id.key[1]
t.CODE = U.profile_code
t.REVISION = U.latest.revision
t.NAME = U.profile_name
t.REVENUE = U.revenue
dwh.PEOPLE = t

t = target(shop.Expected, "EXPECTED")
t.ID = shop.Expected.id.key[1]
t.REVENUE = shop.Expected.revenue
dwh.EXPECTED = t

t = target(shop.Current, "CURRENT")
t.ID = shop.Current.id.key[1]
t.NAME = shop.Current.name
t.REVENUE = shop.Current.revenue
dwh.CURRENT = t

t = target(shop.WaitingDeals, "WAITING")
t.ID = shop.WaitingDeals.id.key[1]
t.BUYER = shop.WaitingDeals.buyer.id.key[1]
dwh.WAITING = t

local Buyers = D.buyer:image{"who"}
Buyers.total = D.amount:sum{by = D.buyer}
Buyers.n = D:count{by = D.buyer}
shop.Buyers = Buyers
t = target(shop.Buyers, "BUYERS")
t.ID = shop.Buyers.who.id.key[1]
t.TOTAL = shop.Buyers.total
t.N = shop.Buyers.n
dwh.BUYERS = t

local name = D.buyer.profile_name
local Names = name:image{"name"}
Names.total = D.amount:sum{by = name}
Names.n = D:count{by = name}
shop.Names = Names
t = target(shop.Names, "NAMES")
t.NAME = shop.Names.name
t.TOTAL = shop.Names.total
t.N = shop.Names.n
dwh.NAMES = t
"#;

/// The accepted states and the four sets of §5.1.4 from the raw documents.
const ORACLE: &str = "
CREATE TEMP VIEW user_state AS SELECT s.id,s.revision,
    CASE WHEN version=1 AND json_type(params,'$.name')='text' THEN 1
         WHEN version<>-1 THEN -2 END AS label,
    CASE WHEN version=1 THEN json_extract(params,'$.name') END AS name
  FROM USERS s JOIN BATCHES b ON b.source='raw.USERS' AND b.batch_id=s._batch_id;
CREATE TEMP VIEW deal_state AS SELECT s.id,s.revision,s.version,
    json_extract(params,'$.buyer') AS buyer, json_extract(params,'$.amount') AS amount,
    json_extract(params,'$.friend_no') AS friend_no
  FROM DEALS s JOIN BATCHES b ON b.source='raw.DEALS' AND b.batch_id=s._batch_id;
CREATE TEMP VIEW last_user AS SELECT * FROM user_state s
  WHERE NOT EXISTS (SELECT 1 FROM user_state o WHERE o.id=s.id AND o.revision>s.revision);
CREATE TEMP VIEW deal AS SELECT * FROM deal_state s WHERE version=1
  AND NOT EXISTS (SELECT 1 FROM deal_state o WHERE o.id=s.id AND o.revision>s.revision);
CREATE TEMP VIEW known AS SELECT id FROM user_state
  UNION SELECT buyer FROM deal_state WHERE buyer IS NOT NULL;
CREATE TEMP VIEW people AS SELECT k.id,
    CASE WHEN u.id IS NULL THEN 0 ELSE coalesce(u.label,-1) END AS code, u.revision,
    CASE WHEN u.label=1 THEN u.name END AS name,
    (SELECT sum(amount) FROM deal d WHERE d.buyer=k.id) AS revenue
  FROM known k LEFT JOIN last_user u ON u.id=k.id;";

/// Table, its columns and the independent definition of its rows.
const TARGETS: [(&str, &str, &str); 7] = [
    (
        "DEALS",
        "ID,BUYER,AMOUNT,CODE,NAME,REVISION,FRIEND,FRIEND_CODE",
        "SELECT d.id,d.buyer,d.amount,p.code,p.name,p.revision,f.id,f.code FROM deal d
         LEFT JOIN people p ON p.id=d.buyer LEFT JOIN people f ON f.id=d.friend_no",
    ),
    (
        "BUYERS",
        "ID,TOTAL,N",
        "SELECT buyer,sum(amount),count(*) FROM deal WHERE buyer IS NOT NULL GROUP BY buyer",
    ),
    ("PEOPLE", "ID,CODE,REVISION,NAME,REVENUE", "SELECT id,code,revision,name,revenue FROM people"),
    ("EXPECTED", "ID,REVENUE", "SELECT id,revenue FROM people WHERE code=0"),
    ("CURRENT", "ID,NAME,REVENUE", "SELECT id,name,revenue FROM people WHERE code=1"),
    (
        "WAITING",
        "ID,BUYER",
        "SELECT d.id,d.buyer FROM deal d JOIN people p ON p.id=d.buyer WHERE p.code=0",
    ),
    (
        "NAMES",
        "NAME,TOTAL,N",
        "SELECT p.name,sum(d.amount),count(*) FROM deal d JOIN people p ON p.id=d.buyer
         WHERE p.name IS NOT NULL GROUP BY p.name",
    ),
];

fn directory(c: &Case) -> &Path {
    Path::new(c.dwh.path().unwrap()).parent().unwrap()
}

fn case(model: &str) -> Case {
    let c = Case::empty(model);
    producer::registry(&c.raw);
    for table in ["USERS", "DEALS"] {
        producer::family(&c.raw, table, &[]);
    }
    c.raw.execute_batch(ORACLE).unwrap();
    c
}

/// The same deliveries and managed tables in a new project. It has neither
/// the saved model nor the owner process of the original.
fn reopened(c: &Case, model: &str) -> Case {
    let mut copy = Case::empty(model);
    let root = directory(&copy).to_owned();
    for (from, to, name) in [(&c.raw, &mut copy.raw, "raw.db"), (&c.dwh, &mut copy.dwh, "managed.db")] {
        *to = Connection::open_in_memory().unwrap();
        let file = root.join(name);
        fs::remove_file(&file).unwrap();
        from.execute("VACUUM INTO ?", [file.to_str().unwrap()]).unwrap();
        *to = Connection::open(&file).unwrap();
    }
    copy.raw.execute_batch(ORACLE).unwrap();
    copy
}

type Row<'a> = (i64, i64, i64, Option<&'a str>);

fn stage(c: &Case, table: &str, batch: u64, states: &[Row]) {
    c.trace(&format!("{table} {batch} {states:?}"));
    for (id, revision, version, params) in states {
        c.raw
            .execute(
                &format!("INSERT INTO {table} VALUES(?,?,?,?,?)"),
                rusqlite::params![batch, id, revision, version, params],
            )
            .unwrap();
    }
    c.draft(table, batch, false);
}

/// The rows of a target by its key.
fn table(c: &Case, name: &str) -> BTreeMap<String, Vec<Value>> {
    let key = if name == "NAMES" { "NAME" } else { "ID" };
    rows(&c.dwh, &format!("SELECT {key},* FROM {name}"))
        .into_iter()
        .map(|mut row| (format!("{:?}", row.remove(0)), row))
        .collect()
}

/// Refresh one target. Its receipt states the exact difference, and a row
/// with equal values is not written again.
fn refresh(c: &Case, name: &str, flags: &[&str]) -> Run {
    let exists = !rows(&c.dwh, &format!("SELECT 1 FROM sqlite_master WHERE name='{name}'")).is_empty();
    let before = if exists { table(c, name) } else { BTreeMap::new() };
    let run = c.run(name, flags);
    let after = table(c, name);
    let time = rows(&c.dwh, &format!("SELECT name FROM pragma_table_info('{name}')"))
        .iter()
        .position(|column| column == &[Value::Text("updated_at".into())])
        .expect("updated_at");
    let values = |row: &Vec<Value>| {
        let mut row = row.clone();
        row.remove(time);
        row
    };
    let (mut inserted, mut updated) = (0, 0);
    for (key, row) in &after {
        match before.get(key) {
            None => inserted += 1,
            Some(old) if values(old) != values(row) => updated += 1,
            Some(old) if run.plan.action == Action::Incremental => {
                assert_eq!(old, row, "{name}: an untouched row was written")
            }
            Some(_) => {}
        }
    }
    let deleted = before.keys().filter(|key| !after.contains_key(*key)).count() as u64;
    let counters = &run.receipt.counters;
    assert_eq!(
        (counters.inserted, counters.updated, counters.deleted),
        (inserted, updated, deleted),
        "{name}"
    );
    run
}

/// A target is refreshed after the tables it reads. The promises of a link
/// decide whether the deals read the table of people or the other way round.
const DEALS_FIRST: [&str; 7] = ["DEALS", "BUYERS", "PEOPLE", "EXPECTED", "CURRENT", "WAITING", "NAMES"];
const PEOPLE_FIRST: [&str; 7] = ["BUYERS", "PEOPLE", "EXPECTED", "CURRENT", "DEALS", "WAITING", "NAMES"];

/// Refresh every target after a delivery. The tables of the first cut appear
/// one by one, so its second pass settles which of them each target reads.
fn refresh_all(c: &Case, batch: u64, order: [&str; 7]) {
    let passes: &[(Action, &[&str])] = match batch {
        1 => &[(Action::Initial, &[]), (Action::Full, &["--full"])],
        _ => &[(Action::Incremental, &[])],
    };
    for (action, flags) in passes {
        for name in order {
            let run = refresh(c, name, flags);
            let inputs = run.plan.request.discovery.iter().flat_map(|d| &d.intervals);
            eprintln!(
                "{name} at {batch}: {:?} {:?}",
                run.plan.action,
                inputs.map(|i| (&i.to.address.table, i.to.version)).collect::<Vec<_>>()
            );
            assert_eq!(run.plan.action, *action, "{name} at {batch}");
        }
    }
}

fn verify(c: &Case) {
    for (name, columns, oracle) in TARGETS {
        c.compare(name, columns, 1, oracle);
    }
}

fn compiled(c: &Case, file: &str, source: &str) -> String {
    let root = directory(c);
    fs::write(root.join(file), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .current_dir(root)
        .args(["sql", file])
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .output()
        .unwrap();
    assert!(output.status.success(), "{file}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

/// Execute an ordinary read over the managed tables.
fn select(c: &Case, sql: &str) -> Vec<Vec<Value>> {
    let db = crate::declarations_api::sql_execution::fixture_database();
    db.execute("ATTACH ? AS dwh", [c.dwh.path().unwrap()]).unwrap();
    let mut found = rows(&db, sql);
    found.sort_by_key(|row| format!("{row:?}"));
    found
}

#[test]
fn every_cut_of_the_reference_model_equals_the_raw_states() {
    let c = case(MODEL);
    let live = |name: &str| format!(r#"{{"name":"{name}"}}"#);
    let (ivan, jan) = (live("Ivan"), live("Jan"));
    let bad = Some(r#"{"name":7,"reason":"number instead of a name"}"#);
    // The users and the deals of each cut.
    let cuts: Vec<(Vec<Row>, Vec<Row>)> = vec![
        // No link, two links before the profile, and a mere number.
        (
            vec![],
            vec![
                (41, 1, 1, Some(r#"{"amount":60,"friend_no":99}"#)),
                (42, 1, 1, Some(r#"{"buyer":17,"amount":100,"friend_no":null}"#)),
                (43, 1, 1, Some(r#"{"buyer":17,"amount":40,"friend_no":17}"#)),
            ],
        ),
        (vec![(17, 7, 1, Some(&ivan))], vec![]),
        // The buyer changes and the previous group loses one deal.
        (vec![], vec![(42, 3, 1, Some(r#"{"buyer":23,"amount":170,"friend_no":31}"#))]),
        // A late state is not the last one, but it is evidence of 31.
        (vec![], vec![(42, 2, 1, Some(r#"{"buyer":31,"amount":120}"#))]),
        (vec![(17, 9, 1, bad), (23, 1, 1, Some(&jan))], vec![]),
        // A late deletion hides behind the error. The first state of 31 is
        // a deletion.
        (vec![(17, 8, -1, None), (31, 1, -1, None)], vec![]),
        (vec![(17, 10, -1, None)], vec![(41, 2, 1, Some(r#"{"buyer":17,"amount":60}"#))]),
        // The object returns under the name of another one.
        (vec![(17, 11, 1, Some(&jan))], vec![]),
        // A link and its profile arrive in one cut, the last link leaves.
        (
            vec![(55, 1, 1, Some(&ivan))],
            vec![
                (42, 4, -1, None),
                (43, 2, 1, Some(r#"{"buyer":55,"amount":40}"#)),
                (44, 1, 1, Some(r#"{"buyer":61,"amount":-40,"friend_no":99}"#)),
            ],
        ),
        // An unmentioned user arrives and is found by the search.
        (vec![(99, 1, 1, Some(&ivan))], vec![]),
    ];
    let read = |set: &str| {
        format!(
            "local n = tq.namespace(\"shop\")\ntq.use(n)\nlocal row = n.{set}\n\
             local out = n.{set}:with_namespace(tq.file_namespace(\"q\"))\n"
        )
    };
    let people = compiled(
        &c,
        "people.lua",
        &(read("User") + "out.who = row.id\nout.code = row.profile_code\nout.revenue = row.revenue\nreturn out\n"),
    );
    let waiting = compiled(
        &c,
        "waiting.lua",
        &(read("Deal") + "out.no = row.id\nout.who = row.buyer.id\nout.code = row.buyer.profile_code\nreturn out\n"),
    );
    for (index, (users, deals)) in cuts.iter().enumerate() {
        let batch = index as u64 + 1;
        eprintln!("cut {batch}");
        for (name, states) in [("USERS", users), ("DEALS", deals)] {
            stage(&c, name, batch, states);
            let run = c.run(&format!("{name}_HISTORY"), &[]);
            assert_eq!(run.receipt.counters.inserted, states.len() as u64);
        }
        refresh_all(&c, batch, DEALS_FIRST);
        verify(&c);
        // An expected object has no state of its own.
        assert_eq!(
            rows(&c.dwh, "SELECT id,revision FROM USERS_HISTORY ORDER BY 1,2"),
            rows(&c.raw, "SELECT id,revision FROM user_state ORDER BY 1,2")
        );
        let id = |key: &str, column: &str| {
            format!(r#"json_object('type',json('{{"@base":["@sdk","history:key:{key}"]}}'),'key',json_array({column}))"#)
        };
        let typed = |sql: &str| {
            let mut found = rows(&c.raw, sql);
            found.sort_by_key(|row| format!("{row:?}"));
            found
        };
        let user = id("7:historyUsers", "id");
        assert_eq!(select(&c, &people), typed(&format!("SELECT code,revenue,{user} FROM people")));
        let (deal, buyer) = (id("7:historyDeals", "d.id"), id("7:historyUsers", "d.buyer"));
        assert_eq!(
            select(&c, &waiting),
            typed(&format!(
                "SELECT p.code,{deal},CASE WHEN d.buyer IS NULL THEN '{{\"type\":\"Null\",\"key\":[]}}' ELSE {buyer} END
                 FROM deal d LEFT JOIN people p ON p.id=d.buyer"
            ))
        );
        // A full calculation in a new project finds nothing to change.
        let copy = reopened(&c, MODEL);
        for (name, _, _) in TARGETS {
            let run = refresh(&copy, name, &["--full"]);
            let counters = &run.receipt.counters;
            assert_eq!((counters.inserted, counters.updated, counters.deleted), (0, 0, 0), "{name}");
        }
        verify(&copy);
    }
}

/// Every table of the managed database, including its journals and heads.
fn dump(c: &Case) -> Vec<(String, Vec<String>)> {
    let names = rows(&c.dwh, "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name");
    names
        .into_iter()
        .map(|name| {
            let Value::Text(name) = &name[0] else { unreachable!() };
            let mut found: Vec<_> = rows(&c.dwh, &format!("SELECT * FROM \"{name}\""))
                .iter()
                .map(|row| format!("{row:?}"))
                .collect();
            found.sort();
            (name.clone(), found)
        })
        .collect()
}

#[test]
fn one_bad_row_rejects_the_whole_delivery_and_changes_nothing() {
    let c = case(MODEL);
    let accept = |batch, users: &[Row], deals: &[Row]| {
        for (name, states) in [("USERS", users), ("DEALS", deals)] {
            stage(&c, name, batch, states);
            c.run(&format!("{name}_HISTORY"), &[]);
        }
        refresh_all(&c, batch, DEALS_FIRST);
        verify(&c);
    };
    accept(
        1,
        &[(17, 1, 1, Some(r#"{"name":"Ivan"}"#))],
        &[(41, 1, 1, Some(r#"{"buyer":17,"amount":5}"#)), (42, 1, 1, Some(r#"{"buyer":23,"amount":7}"#))],
    );
    // The good rows would move a deal, create an expected user and a group.
    let good: [Row; 2] =
        [(41, 2, 1, Some(r#"{"buyer":31,"amount":5}"#)), (43, 1, 1, Some(r#"{"buyer":17,"amount":1}"#))];
    for bad in [
        (44, 1, 1, Some(r#"{"buyer":"17","amount":1}"#)),
        (44, 1, 1, Some(r#"{"buyer":17}"#)),
        (44, 1, 0, Some(r#"{"buyer":17,"amount":1}"#)),
        (42, 1, 1, Some(r#"{"buyer":23,"amount":7}"#)),
    ] {
        let before = (dump(&c), rows(&c.raw, "SELECT * FROM BATCHES ORDER BY 1,2"));
        stage(&c, "DEALS", 2, &[good[0], bad, good[1]]);
        c.reject("DEALS_HISTORY", None);
        assert_eq!((dump(&c), rows(&c.raw, "SELECT * FROM BATCHES ORDER BY 1,2")), before);
        // Refreshing after the refusal reads the previous cut.
        for (name, _, _) in TARGETS {
            assert_eq!(refresh(&c, name, &[]).receipt.counters.written, 0, "{name}");
        }
        verify(&c);
        // The draft was never published, its loader replaces it.
        c.raw.execute_batch("DELETE FROM DEALS WHERE _batch_id=2; DELETE FROM _TQ_DRAFTS").unwrap();
    }
    accept(2, &[], &good);
}

/// Formats of one deal whose buyers are promised differently. None of the
/// last two sets contains the other.
fn promised(promises: &[&str]) -> String {
    let one = "local V1 = Order(1)\nV1:declare(\"buyer\", U | nil)\nV1:declare(\"amount\", tq.Number)\n\
               V1:declare(\"friend_no\", tq.Integer | nil)\nh.Deals = tq.one_of{V1, Order(\"deleted\")}\n";
    assert!(MODEL.contains(one));
    let mut family = String::from("local Own = h.Users.key:image()\nshop.Own = Own\nlocal formats = {}\n");
    for (index, promise) in promises.iter().enumerate() {
        let number = index + 1;
        family += &format!(
            "local V{number} = Order({number})\nV{number}:declare(\"buyer\", {promise})\n\
             V{number}:declare(\"amount\", tq.Number)\nV{number}:declare(\"friend_no\", tq.Integer | nil)\n\
             formats[{number}] = V{number}\n"
        );
    }
    let names: Vec<_> = (1..=promises.len()).map(|n| format!("V{n}")).collect();
    family += &format!("h.Deals = tq.one_of{{{}, Order(\"deleted\")}}\n", names.join(", "));
    MODEL.replace(one, &family)
}

#[test]
fn different_promises_of_one_link_keep_every_deal_and_group() {
    for (order, promises) in [
        // The widest promise admits a user without a profile.
        (DEALS_FIRST, &["shop.Current", "U | nil", "Own"][..]),
        (PEOPLE_FIRST, &["U", "shop.Current", "U:filter(U.profile_code:eq(-1))"][..]),
        // Neither selection contains the other.
        (PEOPLE_FIRST, &["U:filter(U.profile_code:lt(1))", "U:filter(U.profile_code:gt(-1))"][..]),
    ] {
        let model = promised(promises);
        let c = case(&model);
        c.raw
            .execute_batch(&"DROP VIEW people; DROP VIEW known; DROP VIEW deal; CREATE TEMP VIEW deal AS \
                SELECT * FROM deal_state s WHERE version>0 AND NOT EXISTS \
                (SELECT 1 FROM deal_state o WHERE o.id=s.id AND o.revision>s.revision);"
                .to_owned())
            .unwrap();
        c.raw.execute_batch(&ORACLE[ORACLE.find("CREATE TEMP VIEW known").unwrap()..]).unwrap();
        let live = Some(r#"{"name":"Ivan"}"#);
        let bought = |who: i64| format!(r#"{{"buyer":{who},"amount":{who}}}"#);
        let (current, waiting, gone) = (bought(17), bought(23), bought(31));
        // Every deal satisfies the promise of its own format on each cut.
        let format = |who: i64, second: bool| match (promises[0], who) {
            ("shop.Current", 17) => if second { 3 } else { 1 },
            ("shop.Current", 23) => 2,
            ("shop.Current", _) => 3,
            ("U", 17) => if second { 2 } else { 1 },
            ("U", 23) => 1,
            ("U", _) => 3,
            (_, 17) => 2,
            (_, 23) => if second { 2 } else { 1 },
            _ => 1,
        };
        let cuts: [(Vec<Row>, Vec<Row>); 3] = [
            (
                vec![(17, 1, 1, live), (31, 1, -1, None)],
                vec![
                    (1, 1, format(17, false), Some(&current)),
                    (2, 1, format(17, true), Some(&current)),
                    (3, 1, format(23, false), Some(&waiting)),
                    (4, 1, format(23, true), Some(&waiting)),
                    (5, 1, format(31, false), Some(&gone)),
                ],
            ),
            // Deals change their format and buyer without a new profile.
            (
                vec![],
                vec![
                    (1, 2, format(23, false), Some(&waiting)),
                    (3, 2, format(17, true), Some(&current)),
                    (4, 2, -1, None),
                ],
            ),
            (vec![(17, 2, 1, Some(r#"{"name":"Jan"}"#))], vec![]),
        ];
        for (index, (users, deals)) in cuts.iter().enumerate() {
            let batch = index as u64 + 1;
            eprintln!("{promises:?} cut {batch}");
            for (name, states) in [("USERS", users), ("DEALS", deals)] {
                stage(&c, name, batch, states);
                c.run(&format!("{name}_HISTORY"), &[]);
            }
            refresh_all(&c, batch, order);
            verify(&c);
        }
        for (name, _, _) in TARGETS {
            assert_eq!(refresh(&c, name, &["--full"]).receipt.counters.updated, 0, "{name}");
        }
        verify(&c);
    }
}

/// A deal names a user or another deal. Every stored field of the named
/// object belongs to it, not to the deal that holds the link.
const PARTIES: &str = r#"
local Order = tq.history{id = tq.Integer, revision = tq.Integer}
local V1 = Order(1)
V1:declare("buyer", U | nil)
V1:declare("parent", shop.AnyDeal | nil)
V1:declare("amount", tq.Number)
h.Deals = tq.one_of{V1, Order("deleted")}
shop.AnyDeal = h.Deals:known()
local deals = stored(h.Deals, "DEALS")
deals.BUYER = h.Deals.buyer.id.key[1]
deals.PARENT = h.Deals.parent.id.key[1]
deals.AMOUNT = h.Deals.amount
dwh.DEALS_HISTORY = deals

shop.Deal = h.Deals:current()
local D = shop.Deal
D.party = D.parent:is_not():choose(D.parent, D.buyer)
shop.Party = tq.one_of{shop.AnyDeal, U}
local P = shop.Party
P.number = P:case{{P:is(shop.AnyDeal), shop.AnyDeal.id.key[1]}, {P:is(U), U.id.key[1]}}
P.deal_amount = P:case{{P:is(D), D.amount}}

local t = target(D, "DEALS")
t.ID = D.id.key[1]
t.PARTY = D.party.number
t.IS_DEAL = D.party:is(shop.AnyDeal)
t.PARTY_AMOUNT = D.party.deal_amount
dwh.DEALS = t

local number = D.party.number
local Numbers = number:image{"number"}
Numbers.total = D.amount:sum{by = number}
shop.Numbers = Numbers
t = target(shop.Numbers, "NUMBERS")
t.ID = shop.Numbers.number
t.TOTAL = shop.Numbers.total
dwh.NUMBERS = t
"#;

#[test]
fn a_target_stores_the_fields_of_the_object_a_deal_names() {
    let (people, _) = MODEL.split_once("local Order =").unwrap();
    let c = case(&format!("{people}{PARTIES}"));
    c.raw
        .execute_batch(
            "CREATE TEMP VIEW linked AS SELECT d.id,d.amount,coalesce(s.parent,s.buyer) AS party,
                 s.parent IS NOT NULL AS is_deal,
                 (SELECT o.amount FROM deal o WHERE o.id=s.parent) AS party_amount
               FROM deal d JOIN (SELECT id,_batch_id,revision,json_extract(params,'$.parent') AS parent,
                 json_extract(params,'$.buyer') AS buyer FROM DEALS) s
                 ON s.id=d.id AND s.revision=d.revision;",
        )
        .unwrap();
    let live = Some(r#"{"name":"Ivan"}"#);
    let cuts: [(&[Row], &[Row]); 3] = [
        (
            &[(17, 1, 1, live), (1, 1, 1, live)],
            &[
                // Two deals name each other, a third a user with the number
                // of a deal, a fourth a deal that has not arrived.
                (1, 1, 1, Some(r#"{"parent":2,"amount":10}"#)),
                (2, 1, 1, Some(r#"{"parent":1,"amount":20}"#)),
                (3, 1, 1, Some(r#"{"buyer":1,"amount":30}"#)),
                (4, 1, 1, Some(r#"{"parent":9,"buyer":17,"amount":40}"#)),
                (5, 1, 1, Some(r#"{"amount":50}"#)),
            ],
        ),
        // Only the named deals change: their readers keep their own states.
        (
            &[],
            &[(1, 2, 1, Some(r#"{"parent":2,"amount":11}"#)), (9, 1, 1, Some(r#"{"buyer":17,"amount":90}"#))],
        ),
        (&[], &[(2, 2, -1, None), (3, 2, 1, Some(r#"{"parent":4,"amount":30}"#))]),
    ];
    for (index, (users, deals)) in cuts.iter().enumerate() {
        let batch = index as u64 + 1;
        for (name, states) in [("USERS", users), ("DEALS", deals)] {
            stage(&c, name, batch, states);
            c.run(&format!("{name}_HISTORY"), &[]);
        }
        for name in ["DEALS", "NUMBERS"] {
            refresh(&c, name, &[]);
        }
        let verify = || {
            c.compare("DEALS", "ID,PARTY,IS_DEAL,PARTY_AMOUNT", 1, "SELECT id,party,is_deal,party_amount FROM linked");
            c.compare(
                "NUMBERS",
                "ID,TOTAL",
                1,
                "SELECT party,sum(amount) FROM linked WHERE party IS NOT NULL GROUP BY party",
            );
        };
        verify();
        for name in ["DEALS", "NUMBERS"] {
            assert_eq!(refresh(&c, name, &["--full"]).receipt.counters.updated, 0, "{name} at {batch}");
        }
        verify();
    }
}

/// An aggregate over the fields of the named deals, recomputed as a whole.
const LINKS: &str = r#"
D.party_amount = D.party.deal_amount
local link = D.parent.id.key[1]
local Links = link:image{"link"}
Links.received = D.party_amount:sum{by = link}
shop.Links = Links
t = shop.Links:materialized_as{database = "dwh", table = "LINKS", refresh = {mode = "full"}}
t.ID = shop.Links.link
t.RECEIVED = shop.Links.received
dwh.LINKS = t
"#;

/// Rewrite the saved runs of derived tables as the earlier SDK wrote them. A
/// run is sealed by its plan, so its receipt and head follow the new seal.
fn record_earlier_semantics(c: &Case) {
    let earlier = |json: &Value| {
        let Value::Text(json) = json else { panic!("{json:?}") };
        json.replace(r#""refresh_semantics":"v3""#, r#""refresh_semantics":"v2""#)
    };
    let runs = rows(
        &c.dwh,
        "SELECT plan_id,plan,receipt FROM _tq_runs
         WHERE json_extract(receipt,'$.definition.mode')<>'ingest'",
    );
    assert_eq!(runs.len(), 2);
    for run in runs {
        let mut plan: RefreshPlan = serde_json::from_str(&earlier(&run[1])).unwrap();
        let mut receipt: RefreshReceipt = serde_json::from_str(&earlier(&run[2])).unwrap();
        plan.seal();
        receipt.plan_id.clone_from(&plan.plan_id);
        plan.accept(&receipt).unwrap();
        let (id, plan, receipt) = (
            plan.plan_id.clone(),
            serde_json::to_string(&plan).unwrap(),
            serde_json::to_string(&receipt).unwrap(),
        );
        for (sql, values) in [
            ("UPDATE _tq_heads SET plan_id=?1 WHERE plan_id=?2", vec![&id]),
            (
                "UPDATE _tq_publications SET receipt=?1 WHERE json_extract(receipt,'$.plan_id')=?2",
                vec![&receipt],
            ),
            ("UPDATE _tq_runs SET plan_id=?1,plan=?3,receipt=?4 WHERE plan_id=?2", vec![&id, &plan, &receipt]),
        ] {
            let mut values: Vec<_> = values.into_iter().cloned().map(Value::Text).collect();
            values.insert(1, run[0].clone());
            let changed = c.dwh.execute(sql, rusqlite::params_from_iter(values)).unwrap();
            assert_eq!(changed, 1, "{sql}");
        }
    }
}

/// An earlier SDK stored the amount of the deal that holds the link. Neither
/// the model nor the inputs change, so only the semantics recorded in the
/// receipt tell such rows from the correct ones.
#[test]
fn results_of_an_earlier_reading_of_links_are_compared_before_reuse() {
    let (people, _) = MODEL.split_once("local Order =").unwrap();
    let amounts = "SELECT d.id,(SELECT o.amount FROM deal o WHERE o.id=s.parent) FROM deal d
        JOIN links s ON s.id=d.id AND s.revision=d.revision";
    let received = "SELECT s.parent,sum(o.amount) FROM deal d
        JOIN links s ON s.id=d.id AND s.revision=d.revision LEFT JOIN deal o ON o.id=s.parent
        WHERE s.parent IS NOT NULL GROUP BY s.parent";
    // The stored link lets the aggregate be computed from DEALS alone.
    let published = "dwh.DEALS = t\n";
    assert_eq!(PARTIES.matches(published).count(), 1);
    let parties = PARTIES.replace(published, &format!("t.PARENT = D.parent.id.key[1]\n{published}"));
    for (delivered, consumer_first) in [(false, false), (true, false), (false, true), (true, true)] {
        eprintln!("delivered: {delivered}, consumer first: {consumer_first}");
        let c = case(&format!("{people}{parties}{LINKS}"));
        c.raw
            .execute_batch(
                "CREATE TEMP VIEW links AS
                    SELECT id,revision,json_extract(params,'$.parent') AS parent FROM DEALS",
            )
            .unwrap();
        let verify = || {
            c.compare("DEALS", "ID,PARTY_AMOUNT", 1, amounts);
            c.compare("LINKS", "ID,RECEIVED", 1, received);
        };
        stage(&c, "USERS", 1, &[(1, 1, 1, Some(r#"{"name":"Ivan"}"#))]);
        stage(
            &c,
            "DEALS",
            1,
            &[
                (1, 1, 1, Some(r#"{"parent":2,"amount":10}"#)),
                (2, 1, 1, Some(r#"{"parent":1,"amount":20}"#)),
                (3, 1, 1, Some(r#"{"buyer":1,"amount":30}"#)),
            ],
        );
        for name in ["USERS_HISTORY", "DEALS_HISTORY", "DEALS"] {
            c.run(name, &[]);
        }
        let reads_deals = |run: &Run| run.plan.reads.iter().any(|read| read.table == "DEALS");
        assert!(reads_deals(&c.run("LINKS", &[])), "the aggregate must depend on the stored amounts");
        verify();

        // The rows and receipts the earlier SDK left behind.
        c.dwh
            .execute_batch("UPDATE DEALS SET PARTY_AMOUNT=30-PARTY_AMOUNT; UPDATE LINKS SET RECEIVED=30-RECEIVED;")
            .unwrap();
        record_earlier_semantics(&c);
        let wrong = || (table(&c, "DEALS"), table(&c, "LINKS"));
        let before = wrong();
        let history = rows(&c.dwh, "SELECT * FROM DEALS_HISTORY ORDER BY id,revision");

        if delivered {
            // Neither of the linked deals changes.
            stage(&c, "DEALS", 2, &[(3, 2, 1, Some(r#"{"buyer":1,"amount":31}"#))]);
        }
        let source = c.run("DEALS_HISTORY", &[]);
        assert_eq!(source.plan.action, if delivered { Action::Ingest } else { Action::Verify });
        let accepted = rows(&c.dwh, "SELECT * FROM DEALS_HISTORY ORDER BY id,revision");
        assert!(history.iter().all(|state| accepted.contains(state)), "an accepted state was rewritten");

        assert_eq!(c.preview("DEALS").action, Action::FullRequired);
        c.reject("DEALS", None);
        assert_eq!(wrong(), before);
        // A target recomputed as a whole needs no permission to compare.
        let mut order = [("DEALS", &["--full"][..]), ("LINKS", &[])];
        if consumer_first {
            order.reverse();
        }
        for (name, flags) in order {
            let run = refresh(&c, name, flags);
            assert_eq!((run.plan.action, run.receipt.counters.updated), (Action::Full, 2), "{name}");
            if name == "LINKS" {
                // Wrong amounts are never an input of a certified result.
                assert_eq!(reads_deals(&run), !consumer_first);
                c.compare("LINKS", "ID,RECEIVED", 1, received);
                if consumer_first {
                    assert_eq!(table(&c, "DEALS"), before.0);
                }
            }
        }
        verify();
        let journal = rows(&c.dwh, "SELECT old_PARTY_AMOUNT,new_PARTY_AMOUNT FROM DEALS_CHANGES WHERE version=2 ORDER BY key_ID");
        assert_eq!(journal.len(), 2, "readers of the journal see the correction");

        if consumer_first {
            // The repaired table is an input again. Changing the input
            // recomputes the consumer once and finds the same rows.
            let run = refresh(&c, "LINKS", &[]);
            assert!(reads_deals(&run));
            assert_eq!((run.plan.action, run.receipt.counters.updated), (Action::Full, 0));
        }
        // One successful comparison is enough.
        for name in ["DEALS", "LINKS"] {
            assert_eq!(refresh(&c, name, &[]).plan.action, Action::Verify, "{name}");
        }
        stage(&c, "DEALS", 3 - u64::from(!delivered), &[(2, 2, 1, Some(r#"{"parent":1,"amount":25}"#))]);
        c.run("DEALS_HISTORY", &[]);
        assert_eq!(refresh(&c, "DEALS", &[]).plan.action, Action::Incremental);
        refresh(&c, "LINKS", &[]);
        verify();
    }
}
