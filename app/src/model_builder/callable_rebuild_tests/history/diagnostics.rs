//! A builder publishes many tables from one line: an error of a table names
//! its physical address, and the error of an input keeps its own cause.
use super::*;

/// A family whose live branch reads its own key as a reference to a known
/// object, stored as a history and as a current slice (semantics §5.3.1).
const FAMILY: &str = r#"
local h = tq.namespace("history")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local function history(H, name)
    local t = H:materialized_as{database = "dwh", table = name .. "_HISTORY",
        changes = {input = {database = "raw", table = name}}}
    t.id = H.key.id.key[1]
    t.revision = H.revision
    t.VERSION = H.version
    t.GENERATION = H.batch.generation
    t.BATCH_ID = H.batch.batch_id
    return t
end
local User = tq.history{id = tq.String, revision = tq.Integer}
local U1 = User(1)
U1:declare("name", tq.String)
h.Users = tq.one_of{U1, User("deleted")}
local users = history(h.Users, "USERS")
users.NAME = h.Users.name
dwh.USERS_HISTORY = users
shop.User = h.Users:known()

local Account = tq.history{id = tq.String, revision = tq.Integer}
local A1 = Account(1)
A1:declare("user", shop.User)
A1:declare("amount", tq.Number)
h.Accounts = tq.one_of{A1, Account("deleted")}
local H = h.Accounts
local states = history(H, "ACCOUNTS")
states[states:row{id = tq.String}.id] = H.user.id.key[1]
states.AMOUNT = H.amount
dwh.ACCOUNTS_HISTORY = states

shop.Account = H:current()
local live = shop.Account
local rows = live:materialized_as{database = "dwh", table = "ACCOUNTS", refresh = {mode = "incremental"}}
rows.USER_ID = live.id.key[1]
rows.AMOUNT = live.amount
--SLICE
dwh.ACCOUNTS = rows
"#;

const SECOND_READING: &str = r#"local raw = rows:row{USER_ID = tq.String}
rows[raw.USER_ID] = live.user.id.key[1]"#;

fn messages(p: &mut Project) -> Vec<String> {
    saved(p)
        .diagnostics(None)
        .unwrap()
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn a_second_reading_of_a_key_column_is_intake_only() {
    let mut p = Project::new();
    // The history reads its key column a second time. A refresh that
    // writes the reference to a column of its own is accepted as well.
    p.write(
        "shop.lua",
        Some(&FAMILY.replace("--SLICE", "rows.OWNER = live.user.id.key[1]")),
    );
    accepted(&mut p);
    // The same full binding on the refreshed slice is refused, and the
    // message blames the refresh alone and names the table.
    p.write("shop.lua", Some(&FAMILY.replace("--SLICE", SECOND_READING)));
    let messages = messages(&mut p);
    let [message] = messages.as_slice() else {
        panic!("{messages:?}")
    };
    assert!(message.contains("refresh") && message.contains("t[expression]"), "{message}");
    assert!(!message.contains("changes"), "{message}");
    assert!(message.contains("dwh.ACCOUNTS") && !message.contains("ACCOUNTS_HISTORY"), "{message}");
}

#[test]
fn a_table_error_names_its_physical_table_and_an_input_error_its_cause() {
    let mut p = Project::new();
    // One builder line fails for two tables: each names its own address.
    p.write(
        "shop.lua",
        Some(&FAMILY.replace("    t.VERSION = H.version\n", "")),
    );
    let mut reported = messages(&mut p);
    reported.sort();
    let [accounts, users] = reported.as_slice() else {
        panic!("{reported:?}")
    };
    for (message, table) in [(accounts, "dwh.ACCOUNTS_HISTORY"), (users, "dwh.USERS_HISTORY")] {
        assert!(message.contains("version") && message.contains(table), "{message}");
    }
    // A managed table without a binding for a required column.
    p.write(
        "shop.lua",
        Some(&FAMILY.replace("--SLICE", "rows:row{EXTRA = tq.String}")),
    );
    let reported = messages(&mut p);
    let [message] = reported.as_slice() else {
        panic!("{reported:?}")
    };
    assert!(message.contains("EXTRA") && message.contains("dwh.ACCOUNTS"), "{message}");
    // A failed column formula is its own cause: the table adds nothing.
    p.write(
        "shop.lua",
        Some(&FAMILY.replace("--SLICE", "rows.MISSING = live.missing")),
    );
    let reported = messages(&mut p);
    assert!(!reported.is_empty());
    for message in &reported {
        assert!(message.contains("missing") && !message.contains("dwh."), "{message}");
    }
}

#[test]
fn a_key_of_another_type_names_both_types_and_the_role() {
    let mut p = Project::new();
    let source = |key: &str| {
        format!(
            r#"
local shop = tq.namespace("shop")
tq.set_default_namespace(shop)
tq.use(shop)
shop.User = tq.dimension{{key = tq.String}}
shop.Credit = tq.dimension{{key = tq.Integer}}
local C = shop.Credit
C:declare("user", shop.User)
C:declare("drop_id", tq.String)
C:declare("amount", tq.Number)
shop.Balance = tq.dimension{{key = tq.product{{drop_id = tq.String, user_id = tq.String}}}}
local B = shop.Balance
B:declare("owner", shop.User)
local total = C.amount:sum{{by = tq.tuple{{drop_id = C.drop_id, user_id = C.user}}}}
B.credited = total:at(tq.tuple{{drop_id = B.id.key.drop_id, user_id = {key}}})
return B
"#
        )
    };
    p.write("shop.lua", Some(&source("B.owner")));
    accepted(&mut p);
    p.write("shop.lua", Some(&source("B.id.key.user_id")));
    let reported = messages(&mut p);
    let [message] = reported.as_slice() else {
        panic!("{reported:?}")
    };
    // The key holds a string where the aggregate is keyed by a user.
    assert!(message.contains("user_id"), "{message}");
    assert!(message.contains("String") && message.contains("shop.User"), "{message}");
    assert!(!message.contains("selected metric"), "{message}");
}
