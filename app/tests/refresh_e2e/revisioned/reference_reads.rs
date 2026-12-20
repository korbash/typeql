//! Preserve the referring population even when its foreign ID has no live target.
use super::{model, producer, Case};

fn fixture(report: &str) -> Case {
    let source = model();
    let (users, tail) = source.split_once("local DealState").unwrap();
    let user_table = tail
        .split_once("local U = history.User")
        .unwrap()
        .1
        .split_once("local H = history.Deal")
        .unwrap()
        .0;
    let source = format!(
        r#"{users}
local U = history.User{user_table}
local State=tq.history{{id=tq.Integer, revision=tq.Integer}}
local A,B=State(1),State(2)
A:declare("buyer", identity.User)
B:declare("buyer", shop.User)
for _,V in ipairs{{A,B}} do
    V:declare("seller",shop.User)
end
history.Deal=tq.one_of{{A,B,State("deleted")}}
local H=history.Deal
local h=H:materialized_as{{database="dwh",table="DEAL_HISTORY",changes={{input={{database="raw",table="DEALS"}}}}}}
h.id=H.key.id.key[1]
h.revision=H.revision
h.VERSION=H.version
h.GEN=H.batch.generation
h.BATCH_ID=H.batch.batch_id
h.BUYER=H.buyer.id.key[1]
h.SELLER=H.seller.id.key[1]
dwh.DEAL_HISTORY=h
shop.Deal=H:current()
local Deal=shop.Deal
{report}
dwh.REPORT=r
"#
    );
    let c = Case::empty(&source);
    producer::registry(&c.raw);
    c.raw.execute_batch("CREATE TABLE USERS_V1(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,NAME TEXT NOT NULL);
        CREATE TABLE USERS_DELETED(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL);
        CREATE TABLE A(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,BUYER INTEGER NOT NULL,SELLER INTEGER NOT NULL);
        CREATE TABLE B(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,BUYER INTEGER NOT NULL,SELLER INTEGER NOT NULL);
        INSERT INTO USERS_V1 VALUES(1,7,1,'seven');
        INSERT INTO A VALUES(1,17,1,99,7);
        INSERT INTO B VALUES(1,18,1,7,99),(1,19,1,99,99);
        CREATE TEMP VIEW deals AS SELECT * FROM A UNION ALL SELECT * FROM B;
        CREATE TEMP VIEW live AS SELECT u.* FROM USERS_V1 u
          WHERE NOT EXISTS (SELECT 1 FROM USERS_DELETED d WHERE d.id=u.id AND d.revision>u.revision)
            AND NOT EXISTS (SELECT 1 FROM USERS_V1 v WHERE v.id=u.id AND v.revision>u.revision);").unwrap();
    for (family, version, table) in [
        ("USERS", 1, "USERS_V1"),
        ("USERS", 0, "USERS_DELETED"),
        ("DEALS", 1, "A"),
        ("DEALS", 2, "B"),
    ] {
        c.register_schema(family, version + 1, version, table, None);
    }
    producer::manifest(&c.raw, "USERS", 1, false, &[1]);
    producer::manifest(&c.raw, "DEALS", 1, false, &[1, 2]);
    c.run("USER_HISTORY", &[]);
    c.run("DEAL_HISTORY", &[]);
    c
}

fn verify(report: &str, columns: &str, expected: &str) {
    let c = fixture(report);
    for (batch, version, sql) in [
        (1, 1, ""),
        (2, 1, "INSERT INTO USERS_V1 VALUES(2,99,1,'first')"),
        (3, 0, "INSERT INTO USERS_DELETED VALUES(3,99,2)"),
        (4, 1, "INSERT INTO USERS_V1 VALUES(4,99,3,'returned')"),
    ] {
        if batch > 1 {
            c.raw.execute_batch(sql).unwrap();
            producer::manifest(&c.raw, "USERS", batch, false, &[version]);
            c.run("USER_HISTORY", &[]);
        }
        c.run("REPORT", &[]);
        c.compare("REPORT", columns, 1, expected);
    }
}

#[test]
fn branch_targets_and_computed_references_preserve_deals() {
    verify(
        r#"
local r=Deal:materialized_as{database="dwh",table="REPORT",refresh={mode="incremental"}}
r.ID=Deal.id.key[1]
r.BUYER_NAME=Deal.buyer.name
r.CHOSEN=Deal.id.key[1]:eq(17):choose(Deal.buyer,Deal.seller).name
"#,
        "ID,BUYER_NAME,CHOSEN",
        "SELECT d.id,b.name,t.name FROM deals d
LEFT JOIN live b ON d.buyer=b.id
LEFT JOIN live t ON t.id=CASE WHEN d.id=17 THEN d.buyer ELSE d.seller END",
    );
}

#[test]
fn image_of_references_retains_missing_ids_and_nullable_names() {
    verify(
        r#"
local Buyers=Deal.seller:image()
local r=tq.Unit:materialized_as{database="dwh",table="REPORT",refresh={mode="incremental"}}
r.N=Buyers:count()
r.NAMES=Buyers.name:count()
r.LABELS=Buyers.name:coalesce("missing"):count()
"#,
        "N,NAMES,LABELS",
        "SELECT count(*),count(u.name),count(coalesce(u.name,'missing'))
FROM (SELECT seller FROM deals GROUP BY seller) d LEFT JOIN live u ON u.id=d.seller",
    );
}
