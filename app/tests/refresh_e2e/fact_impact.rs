//! A version or state change can alter applicability while both values
//! remain NULL. Only the exact output difference belongs in the journal.
use super::{fixture::Run, rows, Action, Case, Integer};

pub(super) const SOURCE: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

local history=tq.namespace("history")
local State=tq.history{id=tq.Integer,revision=tq.Integer}
local V=State(1)
V:declare("manager_id", tq.Integer)
V:declare("level", tq.Integer)
V:declare("zone", tq.Integer)
V:declare("price", tq.Integer)
V:declare("state", tq.String | nil)
local eligible=V.level:gte(2):and_(V.state:eq("ok"))
V:declare("discount", tq.Integer | nil,{when=eligible})
V:declare("note", tq.String | nil,{when=eligible})
history.User=tq.one_of{V, State("deleted")}
local H=history.User
local h=H:materialized_as{database="dwh",table="USERS_HISTORY",changes={input={database="raw",table="USERS"}}}
h.id=H.key.id.key[1]
h.revision=H.revision
h.VERSION=H.version
h.GENERATION=H.batch.generation
h.BATCH_ID=H.batch.batch_id
h.MANAGER_ID = H.manager_id
h.LEVEL = H.level
h.ZONE = H.zone
h.PRICE = H.price
h.STATE = H.state
h.DISCOUNT = H.discount
h.NOTE = H.note
dwh.USERS_HISTORY=h
shop.User=H:current()
local User=shop.User
local u = User:materialized_as{database="dwh",table="USERS",refresh={mode="incremental"}}
u.ID = User.id.key[1]
u.VERSION=User.version
u.MANAGER_ID = User.manager_id
u.LEVEL = User.level
u.ZONE = User.zone
u.PRICE = User.price
u.STATE = User.state
u.DISCOUNT = User.discount
u.NOTE = User.note
dwh.USERS=u
User.manager = User.id.key[1]:inverse(User.manager_id)

local output = {database="dwh", table="RESULTS", refresh={mode="incremental"}}
"#;

fn update(output: &str, columns: &str, oracle: &str) -> (Case, Run) {
    let c = Case::new(&(SOURCE.to_owned() + output));
    // 1 enters eligibility with NULL, 2 changes version but remains eligible,
    // 3 and 4 change the other argument, 5 only price, 6 only discount.
    // 7 has no delivery but reads the manager (8) leaving eligibility.
    c.raw
        .execute_batch(
            "ALTER TABLE USERS ADD COLUMN MANAGER_ID INTEGER NOT NULL;
         ALTER TABLE USERS ADD COLUMN LEVEL INTEGER NOT NULL;
 ALTER TABLE USERS ADD COLUMN ZONE INTEGER NOT NULL;
         ALTER TABLE USERS ADD COLUMN PRICE INTEGER NOT NULL;
         ALTER TABLE USERS ADD COLUMN STATE TEXT;
         ALTER TABLE USERS ADD COLUMN DISCOUNT INTEGER;
         ALTER TABLE USERS ADD COLUMN NOTE TEXT;
         INSERT INTO USERS(_batch_id,ID,LEVEL,MANAGER_ID,ZONE,PRICE,STATE,DISCOUNT,NOTE)
         VALUES
         (1,1,1,2,7,11,'ok',NULL,NULL),
         (1,2,2,2,7,12,'ok',5,'yes'),
         (1,3,2,1,8,13,'ok',NULL,NULL),
         (1,4,2,4,8,14,NULL,NULL,NULL),
         (1,5,1,4,9,15,'ok',NULL,NULL),
         (1,6,2,6,9,16,'ok',0,NULL),
         (1,7,2,8,10,17,'ok',2,NULL),
         (1,8,2,8,11,18,'ok',7,NULL),
         (2,1,2,2,7,11,'ok',NULL,NULL),
         (2,2,3,2,7,12,'ok',5,'yes'),
         (2,3,2,1,8,13,'no',NULL,NULL),
         (2,4,2,4,8,14,'ok',NULL,NULL),
         (2,5,1,4,9,25,'ok',NULL,NULL),
         (2,6,2,6,9,16,'ok',6,NULL),
         (2,8,1,8,11,18,'ok',NULL,NULL);",
        )
        .unwrap();
    c.publish("USERS", 1, false);
    c.run("USERS", &[]);
    c.run("RESULTS", &[]);
    c.compare("RESULTS", columns, 1, oracle);
    c.publish("USERS", 2, false);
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
t.ID = User.id.key[1]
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
    for column in ["STATE", "LEVEL"] {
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
    c.raw
        .execute_batch(
            "INSERT INTO USERS(_batch_id,ID,LEVEL,MANAGER_ID,ZONE,PRICE,STATE,DISCOUNT,NOTE)
         VALUES (3,6,1,6,8,16,'ok',NULL,NULL)",
        )
        .unwrap();
    c.publish("USERS", 3, true);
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
local Modern = User:filter(User.level:gte(2))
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
        "SELECT ZONE,SUM(PRICE) FROM live_users WHERE LEVEL >= 2 GROUP BY ZONE",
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
