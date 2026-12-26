//! A new release slot reads the accepted deliveries again. No accepted
//! (key, revision) may get another branch or value there. The definitions
//! decide only whether both readings can be compared, the rows decide the
//! rest. The generated statements run over SQLite, not over Snowflake.
use super::{super::super::Server, *};
use crate::connectors::{
    snowflake::reread::{emulate, Difference},
    sqlite::{fixture_database, prepare_inline},
};
use crate::server::{
    deploy::{
        snowflake::{tests::opened, Spec, View},
        Proposal,
    },
    Build,
};
use serde_json::json;
use rusqlite::{types::Value as Cell, Connection};
use std::{collections::BTreeMap, rc::Rc};
use typeql_protocol::refresh::{Batch, Definition, JobRole};

const HISTORY: &str = r#"
local shop = tq.namespace("shop")
tq.set_default_namespace(shop)
tq.use(shop)
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V1, V2, Bad = S(1), S(2), S("error")
V1:declare("buyer", tq.Integer)
V1:declare("amount", tq.Number)
V2:declare("buyer", tq.Integer)
V2:declare("amount", tq.Number)
Bad:declare("buyer", tq.Integer)
Bad:declare("amount", tq.Number | nil)
--NEW
shop.Deals = tq.one_of{V1, V2, Bad, S("deleted")}
local H = shop.Deals
local log = STORED
log:with_inverse{V1, V2, Bad}
warehouse = tq.namespace("warehouse")
warehouse.Deals = log
"#;

const VIEW: &str = r#"H:changes{input = {database = "EXAMPLE.LANDING", table = "DEALS"},
    json = {params = {keys = {amount = "sum"}}}}
log.id = H.key.id.key[1]"#;

const TABLE: &str = r#"H:materialized_as{database = "EXAMPLE.STORE", table = "DEALS",
    changes = {input = {database = "EXAMPLE.LANDING", table = "DEALS"}}}
log.id = H.key.id.key[1]
log.revision = H.revision
log.VERSION = H.version
log.GENERATION = H.batch.generation
log.BATCH_ID = H.batch.batch_id
log.BUYER = H.buyer
log.AMOUNT = H.amount"#;

const THIRD: &str = "local V3 = S(3)\nV3:declare(\"buyer\", tq.Integer)\nV3:declare(\"amount\", tq.Number)";

/// One saved model compiled for both slots.
struct Compiled {
    build: Build,
    spec: Spec,
    owner: Value,
    /// The queries that decode the first four deliveries.
    decoders: Vec<String>,
}

impl Compiled {
    fn new(f: &mut Fixture, source: &str, slot: &str) -> Self {
        let root = std::env::temp_dir().join(format!("typeql-slot-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
        fs::write(root.join("deals.lua"), source).unwrap();
        let model = ModelBuilder::owned(Workspace::load(&root).unwrap()).unwrap();
        let mut build = f.build.clone();
        build.build_id = crate::release::request(&f.config, &model, None).unwrap().build;
        build.commit = format!("{}{}", slot.repeat(8), "0".repeat(32));
        let layout = f.config.snowflake.as_ref().unwrap()[0].clone();
        let live = Live { config: f.config.clone() };
        let preview = live.proposal(&model, "warehouse.Deals").unwrap();
        let input = preview.definition.input.clone().unwrap();
        let mut decoders = Vec::new();
        for batch in 1..=4 {
            let reply = model
                .execute_saved(
                    SavedRequest::HistoryDelivery {
                        preview: Box::new(preview.clone()),
                        generation: typeql_protocol::refresh::fingerprint(&input),
                        batch: Batch::registered(&input, batch, false, 1, 0, 1),
                    },
                    || false,
                )
                .unwrap();
            let saved::SavedReply::HistoryDelivery(delivery) = reply else {
                panic!("missing delivery jobs")
            };
            let decode = |j: &&typeql_protocol::refresh::Job| matches!(j.role, JobRole::Decode { .. });
            decoders.push(delivery.jobs.iter().find(decode).unwrap().sql.clone());
        }
        let server = Server::with(&f.config, layout, live);
        let spec = server.planned_spec(&model, &build, &slot.repeat(32)).unwrap();
        let mut plan = server.owner_plan(&model, &build).unwrap();
        let owners = plan["owner"].as_array_mut().unwrap();
        let at = owners.iter().position(|o| o["generation"] == slot.repeat(32)).unwrap();
        let owner = owners.swap_remove(at);
        drop((server, model));
        fs::remove_dir_all(&root).unwrap();
        Self { build, spec, owner, decoders }
    }

    fn definition(&self) -> &Definition {
        &self.spec.definitions["warehouse.Deals"]
    }
}

/// The open slot `a` and the next one `b`.
struct Transition {
    old: Compiled,
    new: Compiled,
}

impl Transition {
    fn new(old: &str, new: &str) -> Self {
        let mut f = Fixture::new();
        let slot = |id: &str| {
            serde_json::from_value(json!({
                "input":{"database":"EXAMPLE","schema":"LANDING"},
                "models":{"database":"EXAMPLE","schema":"STORE"},
                "tech":{"database":"PHYSICAL","schema":"TECH"},
                "slot":id.repeat(32)
            }))
            .unwrap()
        };
        f.config.snowflake = Some(vec![slot("a"), slot("b")]);
        Self { old: Compiled::new(&mut f, old, "a"), new: Compiled::new(&mut f, new, "b") }
    }

    /// The check that every deployment repeats from planning to the switch.
    fn admitted(&self) -> Result<(), String> {
        let (base, before) = (&self.old.build, &self.old.spec);
        let view = View {
            revision: 1,
            layout: before.layout.clone(),
            queue: Default::default(),
            inputs: BTreeMap::from([("EXAMPLE.LANDING.DEALS".into(), 1)]),
            active: opened(base, before, &"a".repeat(32), 1),
        };
        let kept = view.clone();
        let proposal = Proposal {
            number: 2,
            base: base.clone(),
            head: "head".into(),
            merge: self.new.build.clone(),
        };
        let result = self.new.spec.clone().assign(&view, &proposal, &"b".repeat(32)).map(|_| ());
        assert_eq!(view, kept);
        result
    }

    /// Accept batches 1-3 in the open slot and 1-4 in the new one. `after`
    /// may then damage the warehouse.
    fn compare(&self, rows: &[Row], after: &str) -> Result<Vec<Difference>, String> {
        self.admitted()?;
        let db = fixture_database();
        db.execute_batch(
            r#"ATTACH ':memory:' AS TECH;
            ATTACH ':memory:' AS LANDING;
            CREATE TABLE LANDING.DEALS(_batch_id,id,revision,version,params);
            CREATE TABLE LANDING.BATCHES(SOURCE,BATCH_ID,PUBLISHED_AT);
            INSERT INTO LANDING.BATCHES SELECT 'EXAMPLE.LANDING.DEALS',column1,NULL
                FROM (VALUES(1),(2),(3),(4));"#,
        )
        .unwrap();
        for (batch, id, revision, label, document) in rows {
            db.execute(
                "INSERT INTO LANDING.DEALS VALUES(?,?,?,?,CAST(? AS BLOB))",
                rusqlite::params![batch, id, revision, label, document],
            )
            .unwrap();
        }
        for (compiled, slot, last) in [(&self.old, "a", 3), (&self.new, "b", 4)] {
            compiled.accept(&db, &slot.repeat(32), last);
        }
        db.execute_batch(after).unwrap();
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        let owner = json!([self.old.owner, self.new.owner]).to_string();
        let db = Rc::new(db);
        emulate(
            owner.as_bytes(),
            [(&a, self.old.definition()), (&b, self.new.definition())],
            3,
            move |sql| {
                sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::SnowflakeDialect {}, sql)
                    .unwrap_or_else(|e| panic!("{e}: {sql}"));
                for word in ["DISTINCT ", "UNION SELECT"] {
                    assert!(!sql.replace("IS NOT DISTINCT FROM", "").replace("IS DISTINCT FROM", "").contains(word), "{sql}");
                }
                let text = |cell| match cell {
                    Cell::Null => None,
                    Cell::Integer(n) => Some(n.to_string()),
                    Cell::Text(text) => Some(text),
                    other => panic!("unexpected {other:?}"),
                };
                let rows = select(&db, sql).into_iter();
                rows.map(|row| row.into_iter().map(text).collect()).collect()
            },
        )
    }
}

type Row = (i64, i64, i64, i64, Option<&'static str>);

fn local(sql: &str) -> String {
    sql.replace(r#""EXAMPLE"."#, "").replace(r#""PHYSICAL"."#, "")
}

fn select(db: &Connection, sql: &str) -> Vec<Vec<Cell>> {
    let sql = local(sql);
    let mut statement = prepare_inline(db, &sql).unwrap_or_else(|e| panic!("{e}: {sql}"));
    let width = statement.column_count();
    statement
        .query_map([], |row| {
            (0..width)
                .map(|i| row.get(i))
                .collect()
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap_or_else(|e| panic!("{e}: {sql}"))
}

impl Compiled {
    fn accept(&self, db: &Connection, slot: &str, last: usize) {
        let d = self.definition();
        if d.view {
            db.execute_batch(&format!(
                r#"CREATE TABLE TECH."TQ_{slot}___TQ_ACCEPTED"(SOURCE,BATCH_ID);
                INSERT INTO TECH."TQ_{slot}___TQ_ACCEPTED"
                    SELECT SOURCE,BATCH_ID FROM LANDING.BATCHES WHERE BATCH_ID<={last};"#
            ))
            .unwrap();
            return;
        }
        let columns = d.slots.iter().map(|s| format!("\"{}\"", s.name)).collect::<Vec<_>>().join(",");
        let table = format!(r#"TECH."TQ_{slot}__{}""#, d.address.table);
        db.execute_batch(&format!("CREATE TABLE {table}({columns})")).unwrap();
        for decoder in &self.decoders[..last] {
            let places = vec!["?"; d.slots.len()].join(",");
            let rows = select(db, &format!("SELECT {columns} FROM ({decoder}) decoded"));
            for row in rows {
                db.execute(
                    &format!("INSERT INTO {table} VALUES({places})"),
                    rusqlite::params_from_iter(row),
                )
                .unwrap();
            }
        }
    }
}

/// Every document has both names of the amount. The second state of deal 7
/// has none, so the first format does not fit it, and it is not the latest.
const ROWS: [Row; 6] = [
    (1, 7, 1, 1, Some(r#"{"buyer":1,"amount":10.5,"sum":10.5}"#)),
    (1, 7, 2, 1, Some(r#"{"buyer":1}"#)),
    (2, 7, 3, 2, Some(r#"{"buyer":2,"amount":20,"sum":20}"#)),
    (2, 8, 1, 1, Some(r#"{"buyer":3,"amount":30,"sum":30}"#)),
    (3, 8, 2, -1, None),
    // Never accepted by the open slot, so it may be read in any way.
    (4, 9, 1, 3, Some(r#"{"buyer":4,"amount":40,"sum":40}"#)),
];
const LABEL_3: Row = (3, 9, 0, 3, Some(r#"{"buyer":4,"amount":40,"sum":40}"#));

fn with(row: Row) -> Vec<Row> {
    ROWS.into_iter().chain([row]).collect()
}

fn found(kind: &str, states: u64, batch: u64) -> Vec<Difference> {
    vec![Difference { kind: kind.into(), states, batch }]
}

fn forms() -> [(&'static str, String); 2] {
    [VIEW, TABLE].map(|stored| (stored, HISTORY.replace("STORED", stored)))
}

#[test]
fn a_change_that_keeps_every_accepted_state_can_open_a_new_slot() {
    for (stored, model) in forms() {
        let same = Transition::new(&model, &model);
        assert_eq!(same.compare(&with(LABEL_3), "").unwrap(), []);
        let third = model.replace("--NEW", THIRD).replace("{V1, V2, Bad", "{V1, V2, V3, Bad");
        let third = Transition::new(&model, &third);
        assert_eq!(third.compare(&ROWS, "").unwrap(), [], "{stored}");
        // The same change moves a state that was accepted as an error.
        assert_eq!(third.compare(&with(LABEL_3), "").unwrap(), found("another branch", 1, 3));
        let order = |list: &str| {
            let changed = model.replace("log:with_inverse{V1, V2, Bad}", list);
            assert_ne!(changed, model);
            Transition::new(&model, &changed)
        };
        let harmless = order("log:with_inverse{V2, V1, Bad}");
        assert_eq!(harmless.compare(&with(LABEL_3), "").unwrap(), [], "{stored}");
        let overlapping = order("log:with_inverse{Bad, V1, V2}");
        assert_eq!(overlapping.compare(&ROWS, "").unwrap(), found("another branch", 3, 1));
        assert_eq!(overlapping.compare(&[ROWS[1], ROWS[4]], "").unwrap(), [], "{stored}");
    }
}

#[test]
fn a_new_requirement_is_compared_on_revisions_that_are_not_the_latest() {
    for (stored, model) in forms() {
        let changed = model.replace(
            "V1:declare(\"amount\", tq.Number)",
            "V1:declare(\"amount\", tq.Number | nil)",
        );
        let t = Transition::new(&model, &changed);
        assert_eq!(t.compare(&ROWS, "").unwrap(), found("another branch", 1, 1), "{stored}");
        assert_eq!(t.compare(&[ROWS[0], ROWS[2]], "").unwrap(), [], "{stored}");
    }
}

#[test]
fn another_document_key_or_property_is_compared_with_its_nulls() {
    let model = HISTORY.replace("STORED", VIEW);
    let optional = model.replace("tq.Number)", "tq.Number | nil)");
    let renamed = Transition::new(&optional, &optional.replace("\"sum\"", "\"total\""));
    const TOTAL: Row = (2, 5, 1, 1, Some(r#"{"buyer":1,"total":5}"#));
    assert_eq!(renamed.compare(&[ROWS[1]], "").unwrap(), []);
    // A value becomes NULL, then NULL becomes a value.
    let amount = "another value for params.amount";
    assert_eq!(renamed.compare(&ROWS, "").unwrap(), found(amount, 3, 1));
    assert_eq!(renamed.compare(&[TOTAL], "").unwrap(), found(amount, 1, 2));

    let note = "V1:declare(\"note\", tq.String | nil)\n--NEW";
    let noted = optional.replace("--NEW", note);
    const NOTE: Row = (3, 6, 1, 1, Some(r#"{"buyer":1,"note":"x"}"#));
    for t in [Transition::new(&optional, &noted), Transition::new(&noted, &optional)] {
        assert_eq!(t.compare(&ROWS, "").unwrap(), []);
        let note = found("another value for params.note", 1, 3);
        assert_eq!(t.compare(&with(NOTE), "").unwrap(), note);
    }
}

#[test]
fn a_lost_or_extra_accepted_pair_never_goes_unnoticed() {
    for (stored, model) in forms() {
        let t = Transition::new(&model, &model);
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        let forget = |slot: &str| match stored {
            VIEW => format!(r#"DELETE FROM TECH."TQ_{slot}___TQ_ACCEPTED" WHERE BATCH_ID=2"#),
            _ => format!(r#"DELETE FROM TECH."TQ_{slot}__DEALS" WHERE BATCH_ID=2"#),
        };
        let lost = found("an accepted revision is not read", 2, 2);
        assert_eq!(t.compare(&ROWS, &forget(&b)).unwrap(), lost);
        let extra = found("a revision that was not accepted is read", 2, 2);
        assert_eq!(t.compare(&ROWS, &forget(&a)).unwrap(), extra);
    }
}

#[test]
fn incomparable_histories_are_refused_before_any_row_is_read() {
    for (_, model) in forms() {
        for (name, changed) in [
            ("another type", model.replace("tq.Number", "tq.String")),
            ("another key", model.replace("id = tq.Integer, r", "id = tq.String, r")),
        ] {
            assert_ne!(changed, model, "{name}");
            let error = Transition::new(&model, &changed).admitted().expect_err(name);
            assert!(error.starts_with("deploy: "), "{name}: {error}");
        }
    }
}

/// A stored key alone does not name its family, so the definitions do.
#[test]
fn a_reference_keeps_its_family_across_slots() {
    const FAMILIES: &str = "local U = tq.history{id = tq.Integer, revision = tq.Integer}
local W = tq.history{id = tq.Integer, revision = tq.Integer}
shop.Users = tq.one_of{U(1), U(\"deleted\")}
shop.Admins = tq.one_of{W(1), W(\"deleted\")}
shop.User = shop.Users:known()
shop.Admin = shop.Admins:known()
local S =";
    for (_, model) in forms() {
        let model = model.replacen("local S =", FAMILIES, 1).replace("H.buyer", "H.buyer.id.key[1]");
        let buyer = |target: &str| model.replace("\"buyer\", tq.Integer", &format!("\"buyer\", {target}"));
        let user = buyer("shop.User");
        assert!(Transition::new(&user, &buyer("shop.Admin")).admitted().is_err());
        let optional = Transition::new(&user, &buyer("shop.User | nil"));
        assert_eq!(optional.compare(&ROWS, "").unwrap(), []);
    }
}

#[test]
fn another_freshness_promise_does_not_change_accepted_states() {
    let lag = |minutes| {
        let promised = format!("max_lag = tq.minutes({minutes}), changes = {{");
        HISTORY.replace("STORED", &TABLE.replacen("changes = {", &promised, 1))
    };
    assert_ne!(lag(5), lag(9));
    let slower = Transition::new(&lag(5), &lag(9));
    assert_eq!(slower.compare(&ROWS, "").unwrap(), []);
}
