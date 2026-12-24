//! Deliveries of JSON documents (docs/history-input.md). The loader writes
//! one table of fixed shape, the declared branches decide what each row is.
use super::{fixture::Run, revisioned::producer, rows, Case, Integer, Null};
use rusqlite::types::Value;

const USERS: &str = r#"
local history = tq.namespace("history")
local identity = tq.namespace("identity")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local function stored(H, name)
    local t = H:materialized_as{database = "dwh", table = name .. "_HISTORY",
        changes = {input = {database = "raw", table = name}}}
    t.revision = H.revision
    t.VERSION = H.version
    t.GENERATION = H.batch.generation
    t.BATCH_ID = H.batch.batch_id
    return t
end
local U = tq.history{id = tq.Integer, revision = tq.Integer}
history.User = tq.one_of{U(1), U("deleted")}
identity.User = history.User:known()
local users = stored(history.User, "USERS")
users.id = history.User.key.id.key[1]
dwh.USERS_HISTORY = users
"#;

const LIVE: &str = r#"
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V1, V2 = S(1), S(2)
V1:declare("buyer", identity.User)
V1:declare("amount", tq.Number)
V2:declare("buyer", identity.User)
V2:declare("amount", tq.Number)
V2:declare("discount", tq.Number)
"#;

const BAD: &str = r#"
local Bad = S("error")
Bad:declare("buyer", identity.User)
Bad:declare("amount", tq.Number | nil)
history.Deal = tq.one_of{V1, V2, Bad, S("deleted")}
"#;

const DEALS: &str = r#"
local H = history.Deal
local deals = stored(H, "DEALS")
deals.id = H.key.id.key[1]
deals.BUYER = H.buyer.id.key[1]
deals.AMOUNT = H.amount
deals.DISCOUNT = H.discount
"#;

const ORDER: &str = "deals:with_inverse{V1, V2, Bad}\n";

const CURRENT: &str = r#"
dwh.DEALS_HISTORY = deals
shop.Deal = H:current()
local Deal = shop.Deal
local current = Deal:materialized_as{database = "dwh", table = "DEALS", refresh = {mode = "incremental"}}
current.ID = Deal.id.key[1]
current.VERSION = Deal.version
current.BUYER = Deal.buyer.id.key[1]
current.AMOUNT = Deal.amount
current.DISCOUNT = Deal.discount
dwh.DEALS = current
"#;

const KNOWN: &str = r#"
local buyers = identity.User:materialized_as{database = "dwh", table = "BUYERS", refresh = {mode = "full"}}
buyers.ID = identity.User.id.key[1]
dwh.BUYERS = buyers
"#;

fn with_errors() -> String {
    [USERS, LIVE, BAD, DEALS, ORDER, CURRENT, KNOWN].concat()
}

fn without_errors() -> String {
    let family = "history.Deal = tq.one_of{V1, V2, S(\"deleted\")}\n";
    [USERS, LIVE, family, DEALS, CURRENT].concat()
}

fn case(model: &str) -> Case {
    let c = Case::empty(model);
    producer::registry(&c.raw);
    producer::family(&c.raw, "USERS", &[]);
    producer::family(&c.raw, "DEALS", &[]);
    c
}

/// Write the rows exactly as a loader would and announce the delivery.
fn deliver(c: &Case, batch: u64, rows: &[(i64, i64, i64, Option<&str>)]) {
    for (id, revision, version, params) in rows {
        c.raw
            .execute(
                "INSERT INTO DEALS VALUES(?,?,?,?,?)",
                rusqlite::params![batch, id, revision, version, params],
            )
            .unwrap();
    }
    c.draft("DEALS", batch, false);
}

/// A rejected delivery leaves the history, its head and the registry alone.
fn rejected(c: &Case, witnesses: &[&str]) {
    let state = || {
        (
            rows(&c.dwh, "PRAGMA data_version"),
            rows(&c.raw, "SELECT * FROM BATCHES ORDER BY source,batch_id"),
        )
    };
    let before = state();
    let error = c.reject("DEALS_HISTORY", None);
    for witness in witnesses {
        assert!(error.contains(witness), "no {witness} in {error}");
    }
    assert_eq!(state(), before);
}

fn accept(c: &Case) -> Run {
    let run = c.run("DEALS_HISTORY", &[]);
    c.run("DEALS", &[]);
    run
}

#[test]
fn six_deliveries_of_one_deal_follow_the_last_state() {
    let c = case(&with_errors());
    c.publish("USERS", 1, false);
    let live = |version, buyer, amount, discount| {
        vec![vec![Integer(42), Integer(version), Integer(buyer), Integer(amount), discount]]
    };
    let deliveries: [((i64, i64, Option<&str>), Vec<Vec<Value>>, &[i64]); 6] = [
        ((1, 1, Some(r#"{"buyer":17,"amount":100}"#)), live(1, 17, 100, Null), &[17]),
        (
            (3, 2, Some(r#"{"buyer":23,"amount":170,"discount":10}"#)),
            live(2, 23, 170, Integer(10)),
            &[17, 23],
        ),
        (
            (2, 1, Some(r#"{"buyer":31,"amount":120}"#)),
            live(2, 23, 170, Integer(10)),
            &[17, 23, 31],
        ),
        ((4, 2, Some(r#"{"buyer":23}"#)), vec![], &[17, 23, 31]),
        ((5, -1, None), vec![], &[17, 23, 31]),
        (
            (6, 1, Some(r#"{"buyer":17,"amount":200}"#)),
            live(1, 17, 200, Null),
            &[17, 23, 31],
        ),
    ];
    for (index, ((revision, version, params), current, known)) in deliveries.iter().enumerate() {
        let batch = index as u64 + 1;
        deliver(&c, batch, &[(42, *revision, *version, *params)]);
        assert_eq!(accept(&c).receipt.counters.inserted, 1);
        c.assert_rows("DEALS", "ID,VERSION,BUYER,AMOUNT,DISCOUNT", 1, current);
        c.run("BUYERS", &[]);
        let known: Vec<_> = known.iter().map(|id| vec![Integer(*id)]).collect();
        c.assert_rows("BUYERS", "ID", 1, &known);
    }
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT revision,VERSION,BUYER,AMOUNT,BATCH_ID FROM DEALS_HISTORY ORDER BY revision"
        ),
        [
            [Integer(1), Integer(1), Integer(17), Integer(100), Integer(1)],
            [Integer(2), Integer(1), Integer(31), Integer(120), Integer(3)],
            [Integer(3), Integer(2), Integer(23), Integer(170), Integer(2)],
            // The stored label of an error is -2 whatever its loader wrote.
            [Integer(4), Integer(-2), Integer(23), Null, Integer(4)],
            [Integer(5), Null, Null, Null, Integer(5)],
            [Integer(6), Integer(1), Integer(17), Integer(200), Integer(6)],
        ]
    );
}

#[test]
fn a_row_without_its_buyer_rejects_the_delivery_even_with_an_error_branch() {
    for model in [with_errors(), without_errors()] {
        let c = case(&model);
        deliver(
            &c,
            1,
            &[
                (41, 1, 1, Some(r#"{"buyer":17,"amount":1}"#)),
                (42, 7, 1, Some(r#"{"amount":100}"#)),
            ],
        );
        rejected(&c, &["raw.DEALS", "42", "7", "buyer"]);
        // The loader replaces a delivery that was never published.
        c.raw
            .execute_batch("DELETE FROM DEALS WHERE id=42; DELETE FROM _TQ_DRAFTS")
            .unwrap();
        c.draft("DEALS", 1, false);
        assert_eq!(accept(&c).receipt.counters.inserted, 1);
    }
}

#[test]
fn an_unknown_label_needs_an_error_branch() {
    let document = Some(r#"{"buyer":17,"amount":5,"tax":1}"#);
    let c = case(&without_errors());
    deliver(&c, 1, &[(42, 1, 9, document)]);
    rejected(&c, &["raw.DEALS", "9", "version"]);
    let c = case(&with_errors());
    deliver(&c, 1, &[(42, 1, 9, document)]);
    accept(&c);
    assert_eq!(
        rows(&c.dwh, "SELECT VERSION,BUYER,AMOUNT FROM DEALS_HISTORY"),
        [[Integer(-2), Integer(17), Integer(5)]]
    );
    assert!(rows(&c.dwh, "SELECT ID FROM DEALS").is_empty());
}

#[test]
fn labels_zero_and_a_deletion_with_a_document_fit_no_branch() {
    let document = Some(r#"{"buyer":17,"amount":5}"#);
    for (version, params, path) in [
        (0, document, "version"),
        (-1, document, "params"),
        // The JSON null is a document too.
        (-1, Some("null"), "params"),
        (1, None, "params"),
        (1, Some("[17,5]"), "params"),
        (1, Some("{\"buyer\":17,"), "params"),
        (-2, None, "params"),
    ] {
        let c = case(&with_errors());
        deliver(&c, 1, &[(42, 1, version, params)]);
        rejected(&c, &["raw.DEALS", path]);
    }
}

#[test]
fn a_value_must_have_the_exact_notation_of_its_type() {
    for (field, value) in [
        ("buyer", "7.0"),
        ("buyer", "7.5"),
        ("buyer", "\"7\""),
        ("buyer", "true"),
        ("buyer", "null"),
        ("buyer", "[7]"),
        ("amount", "\"5\""),
        ("amount", "false"),
        ("amount", "null"),
        ("amount", "{}"),
    ] {
        let c = case(&without_errors());
        let document = if field == "buyer" {
            format!(r#"{{"buyer":{value},"amount":5}}"#)
        } else {
            format!(r#"{{"buyer":7,"amount":{value}}}"#)
        };
        deliver(&c, 1, &[(42, 1, 1, Some(&document))]);
        rejected(&c, &["raw.DEALS", field]);
    }
    // Keys are exact, a similar one is only an undeclared key.
    let c = case(&without_errors());
    deliver(&c, 1, &[(42, 1, 1, Some(r#"{"Buyer":7,"amount":5}"#))]);
    rejected(&c, &["buyer"]);
}

#[test]
fn optional_fields_accept_a_missing_key_and_numbers_keep_large_integers() {
    let model = without_errors().replace("\"discount\", tq.Number", "\"discount\", tq.Number | nil");
    let c = case(&model);
    deliver(
        &c,
        1,
        &[
            (1, 1, 2, Some(r#"{"buyer":7,"amount":9007199254740993}"#)),
            (2, 1, 2, Some(r#"{"buyer":7,"amount":0.5,"discount":null,"extra":[1]}"#)),
            (3, 1, 2, Some(r#"{"buyer":7,"amount":-3,"discount":0}"#)),
        ],
    );
    accept(&c);
    assert_eq!(
        rows(&c.dwh, "SELECT id,AMOUNT=9007199254740993,DISCOUNT IS NULL FROM DEALS_HISTORY ORDER BY id"),
        [
            [Integer(1), Integer(1), Integer(1)],
            [Integer(2), Integer(0), Integer(1)],
            [Integer(3), Integer(0), Integer(0)],
        ]
    );
}

#[test]
fn overlapping_formats_need_a_declared_order() {
    let model = [USERS, LIVE, BAD, DEALS, CURRENT].concat();
    let error = case(&model).reject("DEALS_HISTORY", None);
    for witness in ["S(1)", "error", "with_inverse"] {
        assert!(error.contains(witness), "no {witness} in {error}");
    }
}

/// An accepted revision keeps the branch and the values it was read with.
#[test]
fn a_new_decoding_order_cannot_move_accepted_states_to_another_branch() {
    let model = with_errors();
    let c = case(&model);
    deliver(&c, 1, &[(1, 1, 2, Some(r#"{"buyer":17}"#)), (2, 1, -1, None)]);
    accept(&c);
    // The only state with a document belongs to the error branch either way.
    let harmless = model.replace(ORDER, "deals:with_inverse{V2, V1, Bad}\n");
    c.revise(&harmless);
    accept(&c);
    deliver(&c, 2, &[(3, 1, 1, Some(r#"{"buyer":17,"amount":100}"#))]);
    accept(&c);
    c.revise(&model.replace(ORDER, "deals:with_inverse{Bad, V1, V2}\n"));
    rejected(&c, &["accepted state has another value for VERSION"]);
}

#[test]
fn a_composite_reference_is_an_object_or_an_array() {
    let model = r#"
local yard = tq.namespace("yard")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(yard)
tq.use(yard)
local Place = tq.history{id = tq.product{site = tq.String, place = tq.Integer}, revision = tq.Integer}
yard.Places = tq.one_of{Place(1), Place("deleted")}
yard.Slot = yard.Places:known()
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V = S(1)
V:declare("slot", yard.Slot)
V:declare("day", tq.Date)
yard.Moves = tq.one_of{V, S("deleted")}
local H = yard.Moves
local t = H:materialized_as{database = "dwh", table = "DEALS_HISTORY",
    changes = {input = {database = "raw", table = "DEALS"}}}
t.id = H.key.id.key[1]
t.revision = H.revision
t.VERSION = H.version
t.GENERATION = H.batch.generation
t.BATCH_ID = H.batch.batch_id
t.SITE = H.slot.id.key.site
t.PLACE = H.slot.id.key.place
t.DAY = H.day
dwh.DEALS_HISTORY = t
"#;
    let c = case(model);
    // The positions of the array follow the canonical order of the roles.
    deliver(
        &c,
        1,
        &[
            (1, 1, 1, Some(r#"{"slot":{"site":"east","place":4},"day":"2026-02-03"}"#)),
            (2, 1, 1, Some(r#"{"slot":[5,"west"],"day":"2026-02-04"}"#)),
        ],
    );
    c.run("DEALS_HISTORY", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT id,SITE,PLACE,DAY FROM DEALS_HISTORY ORDER BY id"),
        [
            [Integer(1), Value::Text("east".into()), Integer(4), Value::Text("2026-02-03".into())],
            [Integer(2), Value::Text("west".into()), Integer(5), Value::Text("2026-02-04".into())],
        ]
    );
    for (slot, day, path) in [
        (r#"{"site":"east"}"#, "2026-02-03", "slot.place"),
        (r#"{"site":1,"place":4}"#, "2026-02-03", "slot.site"),
        (r#"["west",5]"#, "2026-02-03", "slot"),
        ("[5]", "2026-02-03", "slot"),
        ("5", "2026-02-03", "slot"),
        (r#"[5,"west"]"#, "2026-2-3", "day"),
        (r#"[5,"west"]"#, "2026-02-30", "day"),
        (r#"[5,"west"]"#, "2026-02-03T00:00:00Z", "day"),
    ] {
        let c = case(model);
        deliver(&c, 1, &[(1, 1, 1, Some(&format!(r#"{{"slot":{slot},"day":"{day}"}}"#)))]);
        rejected(&c, &[path]);
    }
}

#[test]
fn the_registry_states_the_number_of_delivered_rows() {
    let c = case(&without_errors());
    let document = Some(r#"{"buyer":7,"amount":5}"#);
    deliver(&c, 1, &[(1, 1, 1, document), (2, 1, 1, document)]);
    let state = |rows| {
        c.raw
            .execute("UPDATE _TQ_DRAFTS SET rows=?", [rows])
            .unwrap();
    };
    for wrong in [0, 1, 3] {
        state(wrong);
        rejected(&c, &["raw.DEALS"]);
    }
    state(2);
    accept(&c);
    deliver(&c, 2, &[]);
    assert_eq!(accept(&c).receipt.counters.inserted, 0);
    assert_eq!(
        rows(&c.raw, "SELECT source,batch_id,breaking,rows FROM BATCHES ORDER BY batch_id"),
        [
            [Value::Text("raw.DEALS".into()), Integer(1), Integer(0), Integer(2)],
            [Value::Text("raw.DEALS".into()), Integer(2), Integer(0), Integer(0)],
        ]
    );
}
