//! Read-only inspection of the logical object rows in a semantic database.
use redb::{ReadOnlyDatabase, ReadableDatabase, TableDefinition};
use serde_json::{json, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: inspect_store FILE ROLE [MIN_ID]")?;
    let role = args.next().ok_or("missing object role")?;
    let minimum: u64 = args.next().map(|id| id.parse()).transpose()?.unwrap_or(0);
    let database = ReadOnlyDatabase::open(path)?;
    let transaction = database.begin_read()?;
    let objects = transaction.open_table(TableDefinition::<u64, &[u8]>::new("objects"))?;
    let mut rows = Vec::new();
    for entry in objects.range(minimum..)? {
        let (id, data) = entry?;
        let record: Value = rmp_serde::from_slice(data.value())?;
        if record["role"] == role {
            rows.push(json!({"id":id.value(),"role":record["role"],"state":record["state"],"body":record["body"]}));
        }
    }
    println!("{}", serde_json::to_string(&rows)?);
    Ok(())
}
