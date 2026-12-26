//! Independent SQLite producer of the documented histories. Only the test
//! driver sees Event. The CLI discovers the batches through the registry.
use super::{producer::manifest, Case};
use rusqlite::params;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Event {
    // ID, revision, version, buyer, amount, status
    Live(i64, i64, i64, i64, Option<i64>, &'static str),
    Deleted(i64, i64),
}

pub(super) fn users(c: &Case) {
    for id in 7..=12 {
        c.raw
            .execute(
                "INSERT INTO USERS_V1 VALUES(1,?,1,?)",
                params![id, format!("Buyer {id}")],
            )
            .unwrap();
    }
    // A real key, known solely from a deletion, is a valid identity.User.
    c.raw
        .execute("INSERT INTO USERS_DELETED VALUES(1,13,1)", [])
        .unwrap();
    manifest(&c.raw, "USERS", 1, false);
}

pub(crate) fn publish(c: &Case, source: &str, batch: i64, breaking: bool, events: &[Event]) {
    c.trace(&format!(
        "publish {source} {batch} breaking={breaking} {events:?}"
    ));
    let tx = c.raw.unchecked_transaction().unwrap();
    for &event in events {
        match event {
            Event::Deleted(id, r) => {
                tx.execute(
                    &format!("INSERT INTO {source}_DELETED VALUES(?,?,?)"),
                    params![batch, id, r],
                )
                .unwrap();
            }
            Event::Live(id, r, v, buyer, amount, status) => {
                tx.execute(
                    &format!("INSERT INTO {source}_V{v} VALUES(?,?,?,?,?,?)"),
                    params![batch, id, r, buyer, amount, status],
                )
                .unwrap();
            }
        }
    }
    tx.commit().unwrap();
    manifest(&c.raw, source, batch, breaking);
}
