//! An application can change on a row absent from every input journal.
//! Compare each published cut to independent joins over the raw operations.
use super::{fixture::Run, Action, Case};

const USERS: &str = r#"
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
User:declare("country", tq.String | nil)
User.manager_country = User.manager.country
User.grand_country = User.manager.manager_country
User.country_alias = User.grand_country

local users = User:materialized_as {
    database = "dwh", table = "USERS",
    changes = {input = {database = "raw", table = "USERS"},
               mutable = {COUNTRY = true, MANAGER_ID = true}},
}
users.ID = User.id
users.VERSION = User.version
users.INGESTED_AT = User.ingested_at
users.MANAGER_ID = User.manager.id
users.COUNTRY = User.country
dwh.USERS = users
"#;

const JOINS: &str = "
    FROM live_users u
    JOIN live_users m ON m.ID = u.MANAGER_ID
    JOIN live_users g ON g.ID = m.MANAGER_ID";

fn exercise(output: &str, columns: &str, oracle: &str, first_change: impl FnOnce(&Run)) {
    let c = Case::new(&(USERS.to_owned() + output));
    c.raw
        .execute_batch(
            "ALTER TABLE USERS ADD COLUMN MANAGER_ID INTEGER;
         ALTER TABLE USERS ADD COLUMN COUNTRY TEXT;
         INSERT INTO USERS(_batch_id,_seq,_op,ID,MANAGER_ID,COUNTRY) VALUES
           (1,1,'update',1,2,'a'),   (1,2,'update',2,3,'b'),
           (1,3,'update',3,3,'red'), (1,4,'update',4,4,'blue'),
           (1,5,'update',5,1,'c'),   (1,6,'update',6,4,'d');",
        )
        .unwrap();
    let publish = |batch| {
        let initial = batch == 1;
        c.publish(
            "USERS",
            batch,
            if initial { "snapshot" } else { "delta" },
            false,
        );
        c.run("USERS", &[]);
        let run = c.run("RESULTS", &[]);
        assert_eq!(
            run.plan.action,
            if initial {
                Action::Initial
            } else {
                Action::Incremental
            }
        );
        c.compare("RESULTS", columns, 1, oracle);
        run
    };
    publish(1);
    // 5 -> 1 -> 2 -> 3 -> 3. Neither 1 nor 5 points directly to 3.
    c.raw
        .execute_batch(
            "INSERT INTO USERS(_batch_id,_seq,_op,ID,MANAGER_ID,COUNTRY)
         VALUES (2,1,'update',3,3,'blue');",
        )
        .unwrap();
    first_change(&publish(2));
    // Move the intermediate reference and change its new target together.
    c.raw
        .execute_batch(
            "INSERT INTO USERS(_batch_id,_seq,_op,ID,MANAGER_ID,COUNTRY)
         VALUES (3,1,'update',2,4,'b'), (3,2,'update',4,4,'green');",
        )
        .unwrap();
    publish(3);
    // A real NULL updates an existing slot and drops a scalar group.
    c.raw
        .execute_batch(
            "INSERT INTO USERS(_batch_id,_seq,_op,ID,MANAGER_ID,COUNTRY)
         VALUES (4,1,'update',4,4,NULL);",
        )
        .unwrap();
    publish(4);
    let full = c.run("RESULTS", &["--full"]);
    assert_eq!(full.plan.action, Action::Full);
    c.compare("RESULTS", columns, 1, oracle);
    let counts = &full.receipt.counters;
    assert_eq!((counts.inserted, counts.updated, counts.deleted), (0, 0, 0));
}

#[test]
fn repeated_self_reference_preserves_each_named_hop() {
    exercise(
        r#"
local t = User:materialized_as{database="dwh", table="RESULTS", refresh={mode="incremental"}}
t.ID = User.id
t.DIRECT = User.manager.country
t.GRAND = User.manager.manager_country
t.DEEP = User.manager.country_alias
dwh.RESULTS = t
"#,
        "ID,DIRECT,GRAND,DEEP",
        &format!(
            "SELECT u.ID, m.COUNTRY, g.COUNTRY, h.COUNTRY {JOINS}
                  JOIN live_users h ON h.ID = g.MANAGER_ID"
        ),
        |run| {
            assert_eq!(run.candidates(None), 0);
            assert_eq!(run.candidates(Some("DIRECT")), 2);
            assert_eq!(run.candidates(Some("GRAND")), 3);
            assert_eq!(run.candidates(Some("DEEP")), 4);
            assert!(
                !run.plan
                    .diagnostics
                    .iter()
                    .any(|d| d.contains("both complete pinned populations")),
                "{:?}",
                run.plan.diagnostics
            );
        },
    );
}

#[test]
fn nested_property_moves_facts_across_a_filter() {
    exercise(
        r#"
local blue = User:filter(User.manager.manager_country:eq("blue"))
local t = blue:materialized_as{database="dwh", table="RESULTS", refresh={mode="incremental"}}
t.ID = blue.id
t.COUNTRY = blue.country
dwh.RESULTS = t
"#,
        "ID,COUNTRY",
        &format!("SELECT u.ID, u.COUNTRY {JOINS} WHERE g.COUNTRY = 'blue'"),
        |run| assert_eq!(run.candidates(None), 3),
    );
}

#[test]
fn nested_group_key_keeps_both_groups_and_unchanged_contributions() {
    exercise(
        r#"
local by = User.manager.manager_country
local groups = by:image{"area"}
groups.n = User:count{by=by}
shop.Groups = groups
local t = shop.Groups:materialized_as{database="dwh", table="RESULTS", refresh={mode="incremental"}}
t.AREA = shop.Groups.area
t.N = shop.Groups.n
dwh.RESULTS = t
"#,
        "AREA,N",
        &format!(
            "SELECT g.COUNTRY, COUNT(*) {JOINS} WHERE g.COUNTRY IS NOT NULL GROUP BY g.COUNTRY"
        ),
        |run| {
            assert_eq!(run.candidates(None), 2);
            assert_eq!(run.candidates(Some("N")), 2);
        },
    );
}
