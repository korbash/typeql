//! Offline model of one protected service schema for the server API. A
//! committed block applies only its writes. Conditions inside a block are
//! checked by tests of the rendered text, never evaluated here.
use super::state::{self, State};
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub(super) const PROJECT: &str = "fixture";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Reply {
    /// Apply the writes and answer "committed".
    #[default]
    Commit,
    /// Apply the writes, then lose the answer.
    CommitLost,
    /// Lose the request before it reaches the database.
    Lost,
    /// A racing writer took the revision first.
    Stale,
}

#[derive(Default)]
pub(super) struct Server {
    pub(super) rev: Cell<u64>,
    pub(super) body: RefCell<Option<String>>,
    owner: RefCell<String>,
    pub(super) active: RefCell<Option<String>>,
    /// RELEASE, MANIFEST, SCOPE and ROUTE of each release row.
    pub(super) releases: RefCell<Vec<[String; 4]>>,
    /// Rows of `_TQ_RUNS` for any lookup by plan ID.
    pub(super) runs: RefCell<db::Rows>,
    pub(super) lookups: RefCell<Vec<String>>,
    pub(super) race_on_lookup: Cell<bool>,
    pub(super) reply: Cell<Reply>,
    /// Readers see no active release despite a committed reply.
    pub(super) hidden: Cell<bool>,
    /// Unescaped blocks of every EXECUTE IMMEDIATE.
    pub(super) blocks: RefCell<Vec<String>>,
}

pub(super) fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|v| Some(v.to_string())).collect()
}

/// The text of a block sent as `EXECUTE IMMEDIATE '<block>'`.
pub(super) fn unescape(sql: &str) -> String {
    sql.strip_prefix("EXECUTE IMMEDIATE '")
        .and_then(|s| s.strip_suffix('\''))
        .expect("one quoted block")
        .replace("''", "'")
        .replace("\\\\", "\\")
}

/// Values of the next `n` SQL string literals after `marker`.
pub(super) fn literals(block: &str, marker: &str, n: usize) -> Vec<String> {
    let start = block
        .find(marker)
        .unwrap_or_else(|| panic!("missing {marker}"))
        + marker.len();
    let mut chars = block[start..].chars().peekable();
    let mut out = Vec::new();
    while out.len() < n {
        match chars.next() {
            Some(',' | ' ' | '\n') => continue,
            Some('\'') => {}
            other => panic!("expected a literal after {marker}, found {other:?}"),
        }
        let mut value = String::new();
        loop {
            match chars.next().expect("closed literal") {
                '\'' if chars.peek() == Some(&'\'') => {
                    chars.next();
                    value.push('\'');
                }
                '\'' => break,
                c => value.push(c),
            }
        }
        out.push(value.replace("\\\\", "\\"));
    }
    out
}

/// Every fragment occurs, in this order.
pub(super) fn ordered(sql: &str, fragments: &[&str]) {
    let mut offset = 0;
    for fragment in fragments {
        offset += sql[offset..]
            .find(fragment)
            .unwrap_or_else(|| panic!("missing or misplaced {fragment}"))
            + fragment.len();
    }
}

impl Server {
    pub(super) fn db(self: &Rc<Self>, scope: AccessScope) -> Db {
        let server = self.clone();
        let db = Db::mock(scope, Box::new(move |sql| server.answer(sql)));
        *self.owner.borrow_mut() = state::owner(&db, PROJECT);
        db
    }

    pub(super) fn state(&self) -> Option<State> {
        let body = self.body.borrow();
        body.as_ref().map(|b| serde_json::from_str(b).unwrap())
    }

    pub(super) fn set_state(&self, state: &State) {
        *self.body.borrow_mut() = Some(serde_json::to_string(state).unwrap());
    }

    fn answer(&self, sql: &str) -> Result<db::Rows> {
        if sql.starts_with("SELECT l.REV, s.PRESENT") {
            let mut rows =
                self.answer("SELECT a.RELEASE, r.MANIFEST, r.SCOPE, r.PROFILE, r.ROUTE,")?;
            if rows.is_empty() {
                rows.push(vec![]);
            }
            return Ok(rows
                .into_iter()
                .map(|mut active| {
                    let mut result = row(&[&self.rev.get().to_string()]);
                    if let Some(body) = &*self.body.borrow() {
                        result.extend(row(&["1", &self.owner.borrow(), body]));
                    } else {
                        result.extend([None, None, None]);
                    }
                    result.push((!active.is_empty()).then(|| "1".into()));
                    active.resize(5, None);
                    result.extend(active);
                    result.extend(row(&["DB", "CONTROL", "WRITER"]));
                    result
                })
                .collect());
        }
        if sql.starts_with("SELECT REV, DATE_PART") {
            return Ok(vec![row(&[&self.rev.get().to_string(), "20123"])]);
        }
        if sql.starts_with("SELECT OWNER_ID, BODY FROM _TQ_SERVER") {
            let owner = self.owner.borrow();
            return Ok(self
                .body
                .borrow()
                .iter()
                .map(|body| row(&[owner.as_str(), body.as_str()]))
                .collect());
        }
        if sql.starts_with("SELECT a.RELEASE, r.MANIFEST, r.SCOPE, r.PROFILE, r.ROUTE,") {
            if self.hidden.get() {
                return Ok(vec![]);
            }
            let active = self.active.borrow();
            let Some(id) = active.as_ref() else {
                return Ok(vec![]);
            };
            let mut rows: db::Rows = self
                .releases
                .borrow()
                .iter()
                .filter(|[release, ..]| release == id)
                .map(|[_, m, s, r]| row(&[id, m, s, "snowflake", r, "DB", "CONTROL"]))
                .collect();
            if rows.is_empty() {
                rows.push(row(&[id]));
            }
            return Ok(rows);
        }
        // Blocks also mention _TQ_RUNS. Only the archive lookup reads rows.
        if sql.starts_with("SELECT REV, TARGET")
            && (sql.contains("FROM _TQ_RUNS WHERE PLAN_ID")
                || sql.contains("\"_TQ_RUNS\" WHERE PLAN_ID"))
        {
            self.lookups.borrow_mut().push(sql.to_owned());
            if self.race_on_lookup.replace(false) {
                self.rev.set(self.rev.get() + 1);
            }
            return Ok(self.runs.borrow().clone());
        }
        if sql.starts_with("EXECUTE IMMEDIATE ") {
            let block = unescape(sql);
            self.blocks.borrow_mut().push(block.clone());
            match self.reply.get() {
                Reply::Lost => return Err("request lost".into()),
                Reply::Stale => {
                    self.rev.set(self.rev.get() + 1);
                    return Ok(vec![row(&["stale: Snowflake writer advanced revision"])]);
                }
                Reply::Commit | Reply::CommitLost => {}
            }
            self.apply(&block)?;
            self.rev.set(self.rev.get() + 1);
            if self.reply.get() == Reply::CommitLost {
                return Err("reply lost".into());
            }
            return Ok(vec![row(&["committed"])]);
        }
        panic!("unexpected SQL {sql}")
    }

    /// Writes of a committed block. A server update matches the exact body.
    fn apply(&self, block: &str) -> Result<()> {
        if block.contains("UPDATE _TQ_SERVER SET BODY=") {
            let [new] =
                <[String; 1]>::try_from(literals(block, "UPDATE _TQ_SERVER SET BODY=", 1)).unwrap();
            let [old] = <[String; 1]>::try_from(literals(block, " AND BODY=", 1)).unwrap();
            if self.body.borrow().as_ref() != Some(&old) {
                return Err("server state changed".into());
            }
            *self.body.borrow_mut() = Some(new);
        }
        let insert = "INSERT INTO _TQ_SERVER (OWNER_ID, BODY) VALUES (";
        if block.contains(insert) {
            let [_, body] = <[String; 2]>::try_from(literals(block, insert, 2)).unwrap();
            *self.body.borrow_mut() = Some(body);
        }
        let release = "INSERT INTO TQ_SERVER_RELEASES (RELEASE, MANIFEST, SCOPE, ROUTE, PROFILE)";
        if block.contains(release) {
            let start = block.find(release).unwrap();
            let values = literals(&block[start..], "VALUES (", 4);
            let row = <[String; 4]>::try_from(values).unwrap();
            self.releases.borrow_mut().push(row);
        }
        for pointer in [
            "INSERT INTO TQ_SERVER_ACTIVE (RELEASE) VALUES (",
            "UPDATE TQ_SERVER_ACTIVE SET RELEASE=",
        ] {
            if block.contains(pointer) {
                let [release] = <[String; 1]>::try_from(literals(block, pointer, 1)).unwrap();
                *self.active.borrow_mut() = Some(release);
            }
        }
        Ok(())
    }
}
