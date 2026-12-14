//! A version or state change can alter applicability while both values
//! remain NULL. Only the exact output difference belongs in the journal.
use super::{fixture::Run, rows, Action, Case, Integer};

const SOURCE: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("version", tq.Integer)
User:declare("ingested_at", tq.Time)
User:declare("manager", User)
User:declare("zone", tq.Integer)
User:declare("price", tq.Integer)
User:declare("state", tq.String | nil)
local eligible = User.version:gte(2):and_(User.state:eq("ok"))
User:declare("discount", tq.Integer | nil, {when = eligible})
User:declare("note", tq.String | nil, {when = eligible})

local users = User:materialized_as{
    database = "dwh", table = "USERS",
    changes = {input = {database = "raw", table = "USERS"},
               mutable = {VERSION=true, STATE=true, PRICE=true, DISCOUNT=true}},
}
users.ID = User.id
users.VERSION = User.version
users.INGESTED_AT = User.ingested_at
users.MANAGER_ID = User.manager.id
users.ZONE = User.zone
users.PRICE = User.price
users.STATE = User.state
users.DISCOUNT = User.discount
users.NOTE = User.note
dwh.USERS = users
local output = {database="dwh", table="RESULTS", refresh={mode="incremental"}}
"#;

fn update(output: &str, columns: &str, oracle: &str) -> (Case, Run) {
    let c = Case::new(&(SOURCE.to_owned() + output));
    // 1 enters eligibility with NULL, 2 changes version but remains eligible,
    // 3 and 4 change the other argument, 5 only price, 6 only discount.
    // 7 has no delivery but reads the manager (8) leaving eligibility.
    c.raw
        .execute_batch(
            "ALTER TABLE USERS ADD COLUMN MANAGER_ID INTEGER;
         ALTER TABLE USERS ADD COLUMN ZONE INTEGER;
         ALTER TABLE USERS ADD COLUMN PRICE INTEGER;
         ALTER TABLE USERS ADD COLUMN STATE TEXT;
         ALTER TABLE USERS ADD COLUMN DISCOUNT INTEGER;
         ALTER TABLE USERS ADD COLUMN NOTE TEXT;
         INSERT INTO USERS(_batch_id,_seq,_op,ID,VERSION,MANAGER_ID,ZONE,PRICE,STATE,DISCOUNT,NOTE)
         VALUES
         (1,1,'update',1,1,2,7,11,'ok',NULL,NULL),
         (1,2,'update',2,2,2,7,12,'ok',5,'yes'),
         (1,3,'update',3,2,1,8,13,'ok',NULL,NULL),
         (1,4,'update',4,2,4,8,14,NULL,NULL,NULL),
         (1,5,'update',5,1,4,9,15,'ok',NULL,NULL),
         (1,6,'update',6,2,6,9,16,'ok',0,NULL),
         (1,7,'update',7,2,8,10,17,'ok',2,NULL),
         (1,8,'update',8,2,8,11,18,'ok',7,NULL),
         (2,1,'update',1,2,2,7,11,'ok',NULL,NULL),
         (2,2,'update',2,3,2,7,12,'ok',5,'yes'),
         (2,3,'update',3,2,1,8,13,'no',NULL,NULL),
         (2,4,'update',4,2,4,8,14,'ok',NULL,NULL),
         (2,5,'update',5,1,4,9,25,'ok',NULL,NULL),
         (2,6,'update',6,2,6,9,16,'ok',6,NULL),
         (2,7,'update',8,1,8,11,18,'ok',NULL,NULL);",
        )
        .unwrap();
    c.publish("USERS", 1, "snapshot", false);
    c.run("USERS", &[]);
    c.run("RESULTS", &[]);
    c.compare("RESULTS", columns, 1, oracle);
    c.publish("USERS", 2, "delta", false);
    c.run("USERS", &[]);
    let run = c.run("RESULTS", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    c.compare("RESULTS", columns, 1, oracle);
    (c, run)
}

#[test]
fn conditional_slots_follow_each_argument_and_the_related_fact() {
    let (c, run) = update(
        r#"
local t = User:materialized_as(output)
t.ID = User.id
t.PRICE = User.price
t.DISCOUNT = User.discount
t.NOTE = User.note
t.MANAGER_NOTE = User.manager.note
t.MANAGER_DISCOUNT = User.manager.discount
dwh.RESULTS = t
"#,
        "ID,PRICE,DISCOUNT,NOTE,MANAGER_NOTE,MANAGER_DISCOUNT",
        "SELECT u.ID,u.PRICE,u.DISCOUNT,u.NOTE,m.NOTE,m.DISCOUNT
           FROM live_users u JOIN live_users m ON m.ID=u.MANAGER_ID",
    );
    for column in ["STATE", "VERSION"] {
        assert!(run.plan.read_equations.iter().any(|e| {
            e.used && e.address.table == "USERS" && e.columns.iter().any(|name| name == column)
        }));
    }
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("PRICE")), 1);
    assert_eq!(run.candidates(Some("NOTE")), 5);
    assert_eq!(run.candidates(Some("DISCOUNT")), 6);
    assert_eq!(run.candidates(Some("MANAGER_NOTE")), 7);
    assert_eq!(run.candidates(Some("MANAGER_DISCOUNT")), 8);
    assert_eq!(
        rows(
            &c.dwh,
            &format!(
                "SELECT new_ID,changed_NOTE,changed_MANAGER_NOTE FROM RESULTS_CHANGES
             WHERE version={} ORDER BY new_ID",
                run.receipt.publication.version
            )
        ),
        [5, 6, 7, 8].map(|id| vec![Integer(id), Integer(0), Integer(0)])
    );
}

#[test]
fn conditional_measure_does_not_expand_count_or_unrelated_sum() {
    let (c, run) = update(
        r#"
local by = User.zone
local groups = by:image{"area"}
groups.total = User.price:sum{by=by}
groups.n = User:count{by=by}
groups.discounted = User.discount:sum{by=by}
groups.notes = User.note:count{by=by}
shop.Groups = groups
local t = shop.Groups:materialized_as(output)
t.AREA = shop.Groups.area
t.TOTAL = shop.Groups.total
t.N = shop.Groups.n
t.DISCOUNTED = shop.Groups.discounted
t.NOTES = shop.Groups.notes
dwh.RESULTS = t
"#,
        "AREA,TOTAL,N,DISCOUNTED,NOTES",
        "SELECT ZONE,SUM(PRICE),COUNT(*),SUM(DISCOUNT),NULLIF(COUNT(NOTE),0)
         FROM live_users GROUP BY ZONE",
    );
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("N")), 0);
    assert_eq!(run.candidates(Some("TOTAL")), 1);
    assert_eq!(run.candidates(Some("DISCOUNTED")), 4);
    assert_eq!(run.candidates(Some("NOTES")), 3);
    assert_eq!(run.receipt.counters.updated, 2);
    // A breaking move changes both groups. The unchanged contribution at
    // the destination must still be included in the replacement measure.
    c.raw.execute_batch(
        "INSERT INTO USERS(_batch_id,_seq,_op,ID,VERSION,MANAGER_ID,ZONE,PRICE,STATE,DISCOUNT,NOTE)
         VALUES (3,1,'update',6,1,6,8,16,'ok',NULL,NULL)"
    ).unwrap();
    c.publish("USERS", 3, "delta", true);
    c.run("USERS", &[]);
    let moved = c.run("RESULTS", &[]);
    assert_eq!(moved.candidates(None), 2);
    assert_eq!(moved.candidates(Some("DISCOUNTED")), 2);
    c.compare(
        "RESULTS",
        "AREA,TOTAL,N,DISCOUNTED,NOTES",
        1,
        "SELECT ZONE,SUM(PRICE),COUNT(*),SUM(DISCOUNT),NULLIF(COUNT(NOTE),0)
         FROM live_users GROUP BY ZONE",
    );
    assert_eq!(c.run("RESULTS", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn filter_membership_moves_totals_without_reading_the_conditional_slot() {
    let (_, run) = update(
        r#"
local Modern = User:filter(User.version:gte(2))
local by = Modern.zone
local groups = by:image{"area"}
groups.total = Modern.price:sum{by=by}
shop.Groups = groups
local t = shop.Groups:materialized_as(output)
t.AREA = shop.Groups.area
t.TOTAL = shop.Groups.total
dwh.RESULTS = t
"#,
        "AREA,TOTAL",
        "SELECT ZONE,SUM(PRICE) FROM live_users WHERE VERSION >= 2 GROUP BY ZONE",
    );
    assert!(!run.plan.read_equations.iter().any(|e| {
        e.used
            && e.columns
                .iter()
                .any(|name| matches!(name.as_str(), "STATE" | "DISCOUNT" | "NOTE"))
    }));
    assert_eq!(run.candidates(None), 2);
    assert_eq!(run.candidates(Some("TOTAL")), 2);
    assert_eq!(run.receipt.counters.updated, 1);
    assert_eq!(run.receipt.counters.deleted, 1);
}
