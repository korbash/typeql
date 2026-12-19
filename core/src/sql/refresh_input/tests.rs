use super::*;
use crate::refresh::Address;
use rusqlite::{Connection, OptionalExtension};

pub(super) fn column(name: &str, ty: P, nullable: bool) -> Column {
    Column {
        name: name.into(),
        nullable,
        physical_type: Some(ty),
        ..Default::default()
    }
}

pub(super) fn batch(rows: u64) -> Batch {
    Batch {
        batch_id: 2,
        rows,
        breaking: false,
        published_at: 1700000000,
        published_at_nanos: 0,
        fingerprint: "a".repeat(64),
    }
}

pub(super) fn contract() -> Changes {
    Changes {
        view: false,
        input: Address {
            database: "raw".into(),
            table: "stream".into(),
        },
        on_schema_change: Default::default(),
    }
}

pub(super) fn scalar(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0))
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

pub(super) fn query(db: &Connection, jobs: &[Job]) -> std::result::Result<(), String> {
    for job in jobs {
        match &job.role {
            JobRole::PairCandidates => {
                db.execute_batch(&format!(
                    "CREATE TEMP TABLE _tq_pair_candidates AS {}",
                    job.sql
                ))
                .unwrap();
            }
            JobRole::Check | JobRole::PairCheck(_) => {
                let violation = db
                    .query_row(&job.sql, [], |r| {
                        if r.as_ref().column_index("pair_conflict").is_ok() {
                            Ok("pair".to_owned())
                        } else {
                            r.get::<_, String>(0)
                        }
                    })
                    .optional()
                    .unwrap_or_else(|e| panic!("{e}\n{}", job.sql));
                if let Some(reason) = violation {
                    return Err(reason);
                }
            }
            JobRole::Patch { batch: Some(_) } => {
                db.execute_batch(&format!(
                    "DROP TABLE IF EXISTS temp.patch;
                    CREATE TEMP TABLE patch AS {}",
                    job.sql
                ))
                .unwrap_or_else(|e| panic!("{e}\n{}", job.sql));
            }
            _ => panic!("unexpected source job"),
        }
    }
    Ok(())
}
