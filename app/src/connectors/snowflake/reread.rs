//! Compare the accepted states of one history in two release slots. The old
//! reading comes from the owner's attestation of the open slot, so neither
//! its model nor its SDK is needed.
use super::{db::Db, Definition, Result};
use typeql_protocol::refresh::AccessScope;

/// One release slot: its run archive and the definition of its history.
#[derive(Clone, Copy)]
pub(crate) struct Slot<'a> {
    pub runs: Option<&'a str>,
    pub definition: &'a Definition,
}

/// States that differ in one way, and the first delivery with such a state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Difference {
    pub kind: String,
    pub states: u64,
    pub batch: u64,
}

pub(crate) fn reread(
    scope: &AccessScope,
    old: Slot<'_>,
    new: Slot<'_>,
    last: u64,
) -> std::result::Result<Vec<Difference>, String> {
    let open = |slot: Slot<'_>| Db::open_for_generation(scope, slot.runs);
    let run = || compare(&open(old)?, &open(new)?, old, new, last);
    run().map_err(|_| "server: cannot compare the accepted revisions of two slots".into())
}

fn compare(
    before: &Db,
    after: &Db,
    old: Slot<'_>,
    new: Slot<'_>,
    last: u64,
) -> Result<Vec<Difference>> {
    for (db, slot) in [(before, old), (after, new)] {
        if let Some(routes) = db.inline.as_ref().filter(|_| slot.definition.view) {
            routes.check(slot.definition)?;
        }
    }
    let sql = typeql_core::refresh::reread_sql(
        (&before.physical(&old.definition.address)?, old.definition),
        (&after.physical(&new.definition.address)?, new.definition),
        last,
    )?;
    // Each slot expands only its own physical names. The connection of the
    // new one does it for the second side.
    after
        .query(&before.routed(&sql)?)?
        .into_iter()
        .map(|row| match <[Option<String>; 3]>::try_from(row) {
            Ok([Some(kind), Some(states), Some(batch)]) => Ok(Difference {
                kind,
                states: states.parse()?,
                batch: batch.parse()?,
            }),
            _ => Err("server: malformed comparison of accepted revisions".into()),
        })
        .collect()
}

/// Run the comparison of two production slots over a local database.
#[cfg(test)]
pub(crate) fn emulate(
    owner: &[u8],
    slots: [(&str, &Definition); 2],
    last: u64,
    run: impl Fn(&str) -> super::db::Rows + Clone + 'static,
) -> std::result::Result<Vec<Difference>, String> {
    let open = |id: &str| {
        let run = run.clone();
        let scope = serde_json::from_value(serde_json::json!({
            "connection": "test", "role": "writer", "policy": "all"
        }))?;
        let mut db = Db::mock(scope, Box::new(move |sql| Ok(run(sql))));
        db.trusted = true;
        db.database = "PHYSICAL".into();
        db.schema = "TECH".into();
        db.registry.database = "EXAMPLE.LANDING".into();
        db.set_runs_schema(Some(&format!("EXAMPLE.STORE.{id}")))?;
        db.inline = Some(super::inline::Routes::from_bytes(owner, id)?);
        Result::Ok(db)
    };
    let [old, new] = slots.map(|(_, definition)| Slot { runs: None, definition });
    let run = || compare(&open(slots[0].0)?, &open(slots[1].0)?, old, new, last);
    run().map_err(|e| e.to_string())
}
