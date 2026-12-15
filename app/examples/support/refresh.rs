//! Shared input contract for the refresh acceptance test and benchmark.
use rusqlite::Connection;

pub fn model() -> String {
    model_from("```lua\n")
}

pub fn model_from(marker: &str) -> String {
    let source = include_str!("../../../docs/materialization-refresh.md");
    let mut fragments = source
        .split(marker)
        .skip(1)
        .map(|block| block.split_once("```").expect("closed Lua example").0);
    let inputs = fragments.next().expect("documented refresh inputs");
    let totals = fragments.next().expect("documented derived table");
    format!("{inputs}\n{totals}")
}

pub fn raw_schema(db: &Connection) -> rusqlite::Result<()> {
    // One exact input format. The producer guarantees version 1 for both
    // sources. Only the consumer's accepted tables contain INGESTED_AT.
    db.execute_batch(
        "CREATE TABLE BATCHES(
             source TEXT, batch_id INTEGER, kind TEXT, breaking INTEGER,
             rows INTEGER, published_at INTEGER, PRIMARY KEY(source, batch_id));
         CREATE TABLE USERS(
             _batch_id INTEGER, _seq INTEGER, _op TEXT, _updated_at INTEGER,
             ID INTEGER, VERSION INTEGER DEFAULT 1, PRIMARY KEY(_batch_id, _seq));
         CREATE TABLE DEALS(
             _batch_id INTEGER, _seq INTEGER, _op TEXT, _updated_at INTEGER,
             ID INTEGER, BUYER_ID INTEGER, AMOUNT REAL, STATUS TEXT, VERSION INTEGER DEFAULT 1,
             PRIMARY KEY(_batch_id, _seq));",
    )
}
