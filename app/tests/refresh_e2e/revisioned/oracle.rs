//! Rebuild every cut from raw supplier tables. No plan, adapter SQL, managed
//! relations or previous expectations participate in choosing the winners.
use super::{rows, Case};
use rusqlite::{
    types::Value::{self, Integer, Null, Real, Text},
    Connection,
};
use std::collections::BTreeMap;

type Row = Vec<Value>;

#[derive(Debug, Default, PartialEq)]
pub(super) struct Cut {
    pub history: Vec<Row>,
    pub known: Vec<Row>,
    pub live: Vec<Row>,
    pub totals: Vec<Row>,
}

impl Cut {
    pub fn read(raw: &Connection, through: i64) -> Result<Self, String> {
        // Keep SQLite storage classes in the payload. This independently
        // distinguishes integer from real and NULL from zero.
        let mut states: BTreeMap<(i64, i64), (i64, Row)> = BTreeMap::new();
        let mut last = BTreeMap::new();
        let mut counts = BTreeMap::new();
        for batch in 1..=through {
            let query = "SELECT version,input_table FROM SCHEMAS WHERE source='raw.DEALS'";
            let manifest = rows(raw, query);
            for entry in manifest {
                let Integer(version) = entry[0] else {
                    panic!("invalid part")
                };
                let rusqlite::types::Value::Text(table) = &entry[1] else {
                    panic!("missing table")
                };
                let fields = if version == 0 {
                    "NULL,NULL,NULL,NULL".into()
                } else {
                    format!("{version},BUYER_ID,AMOUNT,STATUS")
                };
                for mut row in rows(
                    raw,
                    &format!("SELECT id,revision,{fields} FROM {table} WHERE _batch_id={batch}"),
                ) {
                    let [Integer(id), Integer(rev)] = row[..2] else {
                        panic!("invalid key")
                    };
                    let payload = row.split_off(2);
                    if let Some((first, _)) = states.get(&(id, rev)) {
                        return Err(format!("repeat {id}@{rev} batches {first} and {batch}"));
                    }
                    states.insert((id, rev), (batch, payload));
                    *counts.entry(id).or_insert(0) += 1;
                    let latest = last.entry(id).or_insert(rev);
                    *latest = (*latest).max(rev);
                }
            }
        }
        let mut result = Self::default();
        for (&(id, rev), (batch, payload)) in &states {
            let mut row = vec![Integer(id), Integer(rev), Integer(*batch)];
            row.extend_from_slice(payload);
            result.history.push(row);
        }
        let mut buyers = BTreeMap::new();
        for (id, rev) in last {
            result.known.push(vec![Integer(id), Integer(counts[&id])]);
            let (_, payload) = &states[&(id, rev)];
            if payload[0] == Null {
                continue;
            }
            let mut row = vec![Integer(id)];
            row.extend_from_slice(payload);
            result.live.push(row);
            let [Integer(_), Integer(buyer), amount, Text(status)] = payload.as_slice() else {
                panic!("unexpected payload {payload:?}")
            };
            if status == "paid" {
                let (total, count) = buyers.entry(*buyer).or_insert((None, 0));
                *count += 1;
                match amount {
                    Null => (),
                    Real(x) => *total.get_or_insert(0.) += x,
                    _ => panic!("unexpected physical amount {amount:?}"),
                }
            }
        }
        for (id, (total, count)) in buyers {
            result
                .totals
                .push(vec![Integer(id), total.map_or(Null, Real), Integer(count)]);
        }
        Ok(result)
    }

    pub fn check_history(&self, c: &Case, generation: &str) {
        let expected = self
            .history
            .iter()
            .map(|row| {
                let mut row = row.clone();
                row.push(Text(generation.to_owned()));
                row
            })
            .collect::<Vec<_>>();
        c.assert_rows(
            "DEAL_HISTORY",
            "id,revision,BATCH_ID,VERSION,BUYER_ID,AMOUNT,STATUS,GENERATION",
            2,
            &expected,
        );
    }

    pub fn check_current(&self, c: &Case) {
        c.assert_rows("DEALS", "ID,VERSION,BUYER_ID,AMOUNT,STATUS", 1, &self.live);
    }

    pub fn check_known(&self, c: &Case) {
        c.assert_rows("KNOWN_DEALS", "ID,N", 1, &self.known);
    }

    pub fn check_totals(&self, c: &Case) {
        c.assert_rows("BUYER_TOTALS", "BUYER_ID,TOTAL,DEALS", 1, &self.totals);
    }
}
