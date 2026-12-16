//! A single Snowflake statement sees one committed cut. In particular a
//! writer advancing REV during a health probe cannot split the guard from
//! the journal or invalidate an otherwise consistent reader projection.
use super::*;

// Each left join preserves the difference between a missing row and a
// malformed row with NULL values. Any duplicate on either side fans out
// to at least two rows, even if all the values happen to be identical.
pub(super) const SNAPSHOT: &str = "SELECT l.REV, s.PRESENT, s.OWNER_ID, s.BODY, a.PRESENT,
         a.RELEASE, r.MANIFEST, r.SCOPE, r.PROFILE, r.ROUTE,
         CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()
    FROM _TQ_LOCK l
    LEFT JOIN (SELECT 1 AS PRESENT, OWNER_ID, BODY FROM _TQ_SERVER) s ON TRUE
    LEFT JOIN (SELECT 1 AS PRESENT, RELEASE FROM TQ_SERVER_ACTIVE) a ON TRUE
    LEFT JOIN TQ_SERVER_RELEASES r ON r.RELEASE=a.RELEASE LIMIT 2";

pub(in super::super) fn snapshot(db: &Db, project: &str) -> Result<(u64, Option<Status>)> {
    protocols(db)?;
    decode(db, project, db.observed(SNAPSHOT)?)
}

pub(super) fn decode(db: &Db, project: &str, rows: db::Rows) -> Result<(u64, Option<Status>)> {
    if project.trim().is_empty() {
        return Err("server: missing project".into());
    }
    let [row] = rows.as_slice() else {
        return Err("server: missing writer or ambiguous state".into());
    };
    let [Some(rev), present, key, body, pointer, fields @ ..] = row.as_slice() else {
        return Err("server: malformed writer observation".into());
    };
    if fields.len() != 5 {
        return Err("server: malformed writer observation".into());
    }
    let rev = rev.parse()?;
    let stored = match (present.as_deref(), key, body) {
        (None, None, None) => None,
        (Some("1"), Some(key), Some(body)) if key == &owner(db, project) => {
            let state: State = serde_json::from_str(body)?;
            state.validate(db, rev)?;
            Some(state)
        }
        _ => return Err("server: foreign or malformed state".into()),
    };
    let observed = match pointer.as_deref() {
        None if fields.iter().all(Option::is_none) => None,
        Some("1") => Some(release::decode(db, fields)?),
        _ => return Err("release: malformed active pointer".into()),
    };
    let active = release::verify(db, stored.as_ref(), observed)?;
    Ok((rev, stored.map(|s| Status { active, ..view(s) })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn one_cut_distinguishes_empty_state_from_a_dangling_or_ambiguous_row() {
        let count = Rc::new(Cell::new(0));
        let probe = count.clone();
        let scope = AccessScope {
            connection: "test".into(),
            role: "WRITER".into(),
            policy: "all".into(),
        };
        let db = Db::mock(
            scope,
            Box::new(move |sql| {
                probe.set(probe.get() + 1);
                assert!(sql.contains("FROM _TQ_LOCK l"));
                assert!(sql.contains("FROM _TQ_SERVER) s ON TRUE"));
                assert!(sql.contains("FROM TQ_SERVER_ACTIVE) a ON TRUE"));
                assert!(
                    sql.ends_with("LEFT JOIN TQ_SERVER_RELEASES r ON r.RELEASE=a.RELEASE LIMIT 2")
                );
                let mut row = vec![None; 10];
                row[0] = Some("19".into());
                row.extend([
                    Some("DB".into()),
                    Some("CONTROL".into()),
                    Some("WRITER".into()),
                ]);
                Ok(vec![row])
            }),
        );
        assert_eq!(snapshot(&db, "test").unwrap(), (19, None));
        assert_eq!(count.get(), 1);
        let mut row = vec![None; 10];
        row[0] = Some("19".into());
        assert!(decode(&db, "test", vec![row.clone(), row.clone()]).is_err());
        for field in 0..10 {
            let mut bad = row.clone();
            bad[field] = if field == 0 { None } else { Some("1".into()) };
            assert!(decode(&db, "test", vec![bad]).is_err(), "column {field}");
        }
    }
}
