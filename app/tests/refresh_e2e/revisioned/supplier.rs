//! Independent SQLite producer for the multipart protocol. Only the test
//! driver sees Event. The CLI discovers the batches through the registries.
use super::{producer::manifest, Case};
use rusqlite::params;
use std::collections::BTreeSet;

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
    manifest(&c.raw, "USERS", 1, "snapshot", false, &[0, 1]);
}

pub(crate) fn publish(
    c: &Case,
    source: &str,
    batch: i64,
    kind: &str,
    breaking: bool,
    events: &[Event],
) {
    c.trace(&format!(
        "publish {source} {batch} {kind} breaking={breaking} {events:?}"
    ));
    let tx = c.raw.unchecked_transaction().unwrap();
    let mut parts = BTreeSet::new();
    for &event in events {
        match event {
            Event::Deleted(id, r) => {
                parts.insert(0);
                tx.execute(
                    &format!("INSERT INTO {source}_DELETED VALUES(?,?,?)"),
                    params![batch, id, r],
                )
                .unwrap();
            }
            Event::Live(id, r, v, buyer, amount, status) => {
                parts.insert(v);
                tx.execute(
                    &format!("INSERT INTO {source}_V{v} VALUES(?,?,?,?,?,?)"),
                    params![batch, id, r, buyer, amount, status],
                )
                .unwrap();
            }
        }
    }
    tx.commit().unwrap();
    if kind == "snapshot" {
        parts.extend([0, 1, 2]);
    } else if parts.is_empty() {
        parts.insert(2);
    }
    manifest(
        &c.raw,
        source,
        batch,
        kind,
        breaking,
        &parts.into_iter().collect::<Vec<_>>(),
    );
}
