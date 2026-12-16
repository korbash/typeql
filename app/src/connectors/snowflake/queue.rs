//! Durable queue of asynchronous publication requests in the protected
//! control schema. The owner initializes it once in the closed installation.
//! _TQ_PUBLISH_LOCK serializes queue metadata only. The ordinary publisher
//! validates, commits and replays the manifest under the independent _TQ_LOCK.
//! No transaction spans the two locks.
//!
//! ```sql
//! CREATE TABLE _TQ_PUBLISH_LOCK (REV NUMBER(38,0) NOT NULL);
//! INSERT INTO _TQ_PUBLISH_LOCK (REV) VALUES (0);
//! CREATE TABLE _TQ_PUBLISH_REQUESTS (
//!     OWNER_ID VARCHAR(64) NOT NULL,
//!     REQUEST_ID VARCHAR(32) NOT NULL,
//!     REQUEST_KEY VARCHAR(64) NOT NULL,
//!     STATE VARCHAR(9) NOT NULL,
//!     BODY VARCHAR NOT NULL
//! );
//! ```
//!
//! The server role needs SELECT and UPDATE on the lock, and SELECT, INSERT
//! and UPDATE on the operation records. `OWNER_ID` is the
//! owner of the server state in `_TQ_SERVER`; reads and changes are limited
//! to it. `REQUEST_ID` is a UUID in simple form, `REQUEST_KEY` the server's
//! fingerprint of (source, generation, batch_id), `STATE` one of `pending`,
//! `published` and `failed`, and `BODY` the server's opaque JSON document.
//! Snowflake does not enforce keys. The transaction that advances the shared
//! revision checks them instead: one row per request, at most one `pending`
//! or `published` request per key, and only a `pending` row changes, keeping
//! its key. `published` and `failed` rows are final; a `failed` request does
//! not block a corrected one with a new ID.
use super::publish::{open, owner};
use super::*;
use std::collections::BTreeSet;

/// `(id, key, state, body)`.
type Entry = (String, String, String, String);

const STATES: [&str; 3] = ["pending", "published", "failed"];
const INVALID: &str = "server: invalid Snowflake publication queue request";
const MALFORMED: &str = "server: malformed Snowflake publication queue";
const UNREADABLE: &str = "server: cannot read the Snowflake publication queue";
const UNCONFIRMED: &str = "server: reload the Snowflake publication queue before retry";

/// Additional predicate for the publication writer, never an authorization
/// on its own. Heartbeats update only the deadline, never the claim token.
pub(super) fn proof(db: &Db, project: &str, id: &str, token: &str) -> Result<String> {
    if !lower_hex(id, 32) || project.trim().is_empty() {
        return Err(INVALID.into());
    }
    Ok(format!("SELECT COUNT(*)=1 FROM _TQ_PUBLISH_REQUESTS WHERE OWNER_ID={} AND REQUEST_ID={} AND STATE='pending' \
        AND GET(GET(PARSE_JSON(BODY),'claim'),'token')::VARCHAR={}",
        lit(&owner(db,project)), lit(id),lit(token)))
}

/// A read and (optionally) one synchronous CAS. The checked transport lives
/// only until that decision. Snowflake may use different sessions for each
/// request, so the transaction must still check the lock and both keys.
pub(crate) struct View {
    db: Db,
    owner: String,
    pub(crate) rev: u64,
    pub(crate) refused: bool,
    insert_key: Option<String>,
}

impl View {
    pub(crate) fn put(
        self,
        id: &str,
        key: &str,
        state: &str,
        body: &str,
    ) -> std::result::Result<bool, String> {
        let change = Change::parse(id, key, state, body).ok_or(INVALID)?;
        let insert = self.insert_key.is_some();
        if insert && (self.insert_key.as_deref() != Some(key) || state != "pending") {
            return Err(INVALID.into());
        }
        write(&self.db, &self.owner, self.rev, &change, insert).map_err(|e| safe(e, UNCONFIRMED))
    }
}

/// A poll can retrieve a final reply even when the queue lock is unavailable.
pub(crate) fn lookup(
    scope: &AccessScope,
    project: &str,
    id: &str,
) -> std::result::Result<Vec<Entry>, String> {
    let filter = Filter::parse(project, "id", id).ok_or(INVALID)?;
    publish::observe(scope, |db| Ok(lookup_sql(&owner(db, project), &filter)))
        .and_then(|(_, data)| entries(data, &filter))
        .map_err(|e| safe(e, UNREADABLE))
}

/// Observe the revision and the filtered requests in one statement. For
/// enqueue also observe whether a failure of the predecessor requires a
/// barrier. No previous attempt bodies are fetched for that check.
pub(crate) fn observe(
    scope: &AccessScope,
    project: &str,
    filter: &str,
    value: &str,
    previous: Option<&str>,
) -> std::result::Result<(View, Vec<Entry>), String> {
    let filter = Filter::parse(project, filter, value).ok_or(INVALID)?;
    if previous.is_some_and(|k| !matches!(filter, Filter::Key(_)) || !lower_hex(k, 64)) {
        return Err(INVALID.into());
    }
    publish::observe(scope, |db| {
        Ok(snapshot_sql(&owner(db, project), &filter, previous))
    })
    .and_then(|(db, data)| decode(db, project, &filter, data))
    .map_err(|e| safe(e, UNREADABLE))
}

/// A worker claims a previously selected head on a different blocking
/// thread. It must use the exact revision at which ordering was checked.
pub(crate) fn update(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    id: &str,
    key: &str,
    state: &str,
    body: &str,
) -> std::result::Result<bool, String> {
    if project.trim().is_empty() {
        return Err(INVALID.into());
    }
    let change = Change::parse(id, key, state, body).ok_or(INVALID)?;
    open(scope)
        .and_then(|db| write(&db, &owner(&db, project), rev, &change, false))
        .map_err(|e| safe(e, UNCONFIRMED))
}

enum Filter<'a> {
    Id(&'a str),
    Key(&'a str),
    Pending,
}

impl<'a> Filter<'a> {
    fn parse(project: &str, filter: &str, value: &'a str) -> Option<Self> {
        if project.trim().is_empty() {
            return None;
        }
        match filter {
            "id" if lower_hex(value, 32) => Some(Self::Id(value)),
            "key" if lower_hex(value, 64) => Some(Self::Key(value)),
            "pending" if value.is_empty() => Some(Self::Pending),
            _ => None,
        }
    }

    /// Validated hexadecimal values and fixed states only.
    fn sql(&self) -> String {
        match self {
            Self::Id(id) => format!("REQUEST_ID={}", lit(id)),
            Self::Key(key) => format!("REQUEST_KEY={} AND STATE<>'failed'", lit(key)),
            Self::Pending => "STATE='pending'".into(),
        }
    }

    fn admits(&self, id: &str, key: &str, state: &str) -> bool {
        match self {
            Self::Id(value) => id == *value,
            Self::Key(value) => key == *value && state != "failed",
            Self::Pending => state == "pending",
        }
    }
}

/// A validated row. Each value reaches SQL only as a literal.
struct Change<'a> {
    id: &'a str,
    key: &'a str,
    state: &'a str,
    body: &'a str,
}

impl<'a> Change<'a> {
    fn parse(id: &'a str, key: &'a str, state: &'a str, body: &'a str) -> Option<Self> {
        let valid = lower_hex(id, 32)
            && lower_hex(key, 64)
            && STATES.contains(&state)
            && serde_json::from_str::<serde::de::IgnoredAny>(body).is_ok();
        valid.then_some(Self {
            id,
            key,
            state,
            body,
        })
    }
}

/// PRESENT distinguishes an absent request from a malformed row of NULLs.
fn requests(owner: &str, filter: &Filter) -> String {
    format!(
        "SELECT 1 AS PRESENT, REQUEST_ID, REQUEST_KEY, STATE, BODY FROM _TQ_PUBLISH_REQUESTS \
         WHERE OWNER_ID={} AND {}",
        lit(owner),
        filter.sql()
    )
}

fn lookup_sql(owner: &str, filter: &Filter) -> String {
    format!(
        "SELECT q.PRESENT, q.REQUEST_ID, q.REQUEST_KEY, q.STATE, q.BODY, \
         CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE() \
         FROM (SELECT 1 AS ANCHOR) a LEFT JOIN ({}) q ON TRUE LIMIT 2",
        requests(owner, filter)
    )
}

fn snapshot_sql(owner: &str, filter: &Filter, previous: Option<&str>) -> String {
    let failures = previous.map_or_else(|| "0".into(), |key| format!(
        "(SELECT COUNT(*) FROM _TQ_PUBLISH_REQUESTS WHERE OWNER_ID={} AND REQUEST_KEY={} AND STATE='failed')",
        lit(owner), lit(key)
    ));
    format!(
        "SELECT l.REV, l.LOCK_ROWS, {failures}, q.PRESENT, q.REQUEST_ID, q.REQUEST_KEY, q.STATE, q.BODY, \
         CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE() \
         FROM (SELECT MIN(REV) AS REV, COUNT(*) AS LOCK_ROWS FROM _TQ_PUBLISH_LOCK) l \
         LEFT JOIN ({}) q ON TRUE{}",
        requests(owner, filter), if matches!(filter,Filter::Pending) { "" } else { " LIMIT 2" }
    )
}

fn decode(
    db: Db,
    project: &str,
    filter: &Filter,
    mut data: db::Rows,
) -> Result<(View, Vec<Entry>)> {
    let mut stamp = None;
    for row in &mut data {
        let [Some(rev), Some(count), Some(failed), ..] = row.as_slice() else {
            return Err(MALFORMED.into());
        };
        let current = (rev.parse::<u64>()?, failed.parse::<u64>()?);
        if count != "1" || stamp.replace(current).is_some_and(|prior| prior != current) {
            return Err(MALFORMED.into());
        }
        row.drain(..3);
    }
    let (rev, failures) = stamp.ok_or(MALFORMED)?;
    let rows = entries(data, filter)?;
    let insert_key = match filter {
        Filter::Key(key) if rows.is_empty() => Some((*key).to_owned()),
        _ => None,
    };
    Ok((
        View {
            owner: owner(&db, project),
            db,
            rev,
            refused: failures != 0,
            insert_key,
        },
        rows,
    ))
}

/// A competing commit makes the revision stale. Check identity and uniqueness
/// under that same lock, including duplicates outside the read filter.
fn write(db: &Db, owner: &str, rev: u64, change: &Change, insert: bool) -> Result<bool> {
    let (owner, id, key) = (lit(owner), lit(change.id), lit(change.key));
    let (state, body) = (lit(change.state), lit(change.body));
    let mut p = Program::default();
    if change.state != "failed" {
        p.require(format!(
            "SELECT COUNT(*)=0 FROM _TQ_PUBLISH_REQUESTS WHERE OWNER_ID={owner} \
             AND REQUEST_KEY={key} AND STATE<>'failed' AND REQUEST_ID<>{id}"
        ));
    }
    let expected = if insert { 0 } else { 1 };
    p.require(format!(
        "SELECT COUNT(*)={expected} FROM _TQ_PUBLISH_REQUESTS \
         WHERE OWNER_ID={owner} AND REQUEST_ID={id}"
    ));
    if insert {
        p.dml(format!(
            "INSERT INTO _TQ_PUBLISH_REQUESTS (OWNER_ID, REQUEST_ID, REQUEST_KEY, STATE, BODY) \
             VALUES ({owner}, {id}, {key}, {state}, {body})"
        ));
    } else {
        p.dml(format!(
            "UPDATE _TQ_PUBLISH_REQUESTS SET STATE={state}, BODY={body} \
             WHERE OWNER_ID={owner} AND REQUEST_ID={id} AND REQUEST_KEY={key} AND STATE='pending'"
        ));
    }
    p.affected(1);
    let reply = db.query(&p.queue_transaction(rev)?)?;
    match reply.as_slice() {
        [row] if matches!(row.as_slice(), [Some(s)] if s == "committed") => Ok(true),
        [row] if matches!(row.as_slice(), [Some(s)] if s.starts_with("stale: ")) => Ok(false),
        _ => Err(UNCONFIRMED.into()),
    }
}

/// This owner's rows matching `filter`. Snowflake does not enforce keys, so a
/// duplicate request or a second active request for a key fails the read.
fn entries(data: db::Rows, filter: &Filter) -> Result<Vec<Entry>> {
    if data.is_empty() {
        return Err(MALFORMED.into());
    }
    if matches!(data.as_slice(), [row] if row.len()==5 && row.iter().all(Option::is_none)) {
        return Ok(Vec::new());
    }
    let (mut ids, mut active) = (BTreeSet::new(), BTreeSet::new());
    let mut entries = Vec::new();
    for row in data {
        let Ok([Some(present), Some(id), Some(key), Some(state), Some(body)]) =
            <[_; 5]>::try_from(row)
        else {
            return Err(MALFORMED.into());
        };
        if present != "1"
            || !lower_hex(&id, 32)
            || !lower_hex(&key, 64)
            || !STATES.contains(&state.as_str())
            || !filter.admits(&id, &key, &state)
            || !ids.insert(id.clone())
            || (state != "failed" && !active.insert(key.clone()))
        {
            return Err(MALFORMED.into());
        }
        entries.push((id, key, state, body));
    }
    entries.sort_unstable();
    Ok(entries)
}

/// Keep this module's diagnostics. Other errors may describe the connection.
fn safe(error: Box<dyn std::error::Error>, fallback: &str) -> String {
    let message = error.to_string();
    if message == MALFORMED {
        message
    } else {
        fallback.into()
    }
}

fn lower_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::Rows;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    type Outcome<T> = std::result::Result<T, String>;
    type Row = [String; 5];
    type Hook = Box<dyn FnOnce(&Store)>;

    const PROJECT: &str = "fixture";
    const COLUMNS: [&str; 5] = ["OWNER_ID", "REQUEST_ID", "REQUEST_KEY", "STATE", "BODY"];

    /// Local SQL API transport over the `_TQ_PUBLISH_LOCK` revision and the queue
    /// table. It evaluates the statements this module sends, including the
    /// revision check, guards and row count of a server transaction.
    #[derive(Default)]
    struct Store {
        rev: Cell<u64>,
        rows: RefCell<Vec<Row>>,
        hook: RefCell<Option<(&'static str, Hook)>>,
        lose_reply: Cell<bool>,
        sql: RefCell<Vec<String>>,
    }

    impl Store {
        fn server(self: &Rc<Self>, project: &'static str) -> Server {
            Server {
                store: Rc::clone(self),
                project,
            }
        }

        /// Run `hook` once, right before the next statement with `prefix`.
        fn before(&self, prefix: &'static str, hook: impl FnOnce(&Store) + 'static) {
            *self.hook.borrow_mut() = Some((prefix, Box::new(hook)));
        }

        fn seed(&self, owner: &str, (id, key, state, body): Entry) {
            let row: Row = [owner.into(), id, key, state, body];
            self.rows.borrow_mut().push(row);
        }

        /// Write a row without advancing the revision, right before the next
        /// transaction reaches the lock.
        fn sneak(&self, owner: String, row: Entry) {
            self.before("EXECUTE IMMEDIATE", move |store| store.seed(&owner, row));
        }

        /// Evaluate the portable SELECT against a single immutable set of
        /// fixture rows. Supply the SQL API context as three literal values.
        fn snapshot(&self, sql: &str) -> Result<Rows> {
            use rusqlite::{types::ValueRef, Connection};
            let db = Connection::open_in_memory()?;
            db.execute_batch(
                "CREATE TABLE _TQ_PUBLISH_LOCK(REV INTEGER);
                 CREATE TABLE _TQ_PUBLISH_REQUESTS(OWNER_ID, REQUEST_ID, REQUEST_KEY, STATE, BODY);"
            )?;
            db.execute("INSERT INTO _TQ_PUBLISH_LOCK VALUES(?)", [self.rev.get()])?;
            for row in self.rows.borrow().iter() {
                db.execute(
                    "INSERT INTO _TQ_PUBLISH_REQUESTS VALUES(?,?,?,?,?)",
                    rusqlite::params_from_iter(row),
                )?;
            }
            let sql = sql.replace(
                "CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()",
                "'DB','CONTROL','R'",
            );
            let mut query = db.prepare(&sql)?;
            let columns = query.column_count();
            let mut cursor = query.query([])?;
            let mut rows = Vec::new();
            while let Some(row) = cursor.next()? {
                let mut out = Vec::new();
                for column in 0..columns {
                    out.push(match row.get_ref(column)? {
                        ValueRef::Null => None,
                        ValueRef::Integer(n) => Some(n.to_string()),
                        ValueRef::Text(s) => Some(std::str::from_utf8(s)?.to_owned()),
                        other => panic!("unexpected value {other:?}"),
                    });
                }
                rows.push(out);
            }
            Ok(rows)
        }

        fn run(&self, sql: &str) -> Result<Rows> {
            self.sql.borrow_mut().push(sql.into());
            match self.hook.take() {
                Some((prefix, hook)) if sql.starts_with(prefix) => hook(self),
                hook => *self.hook.borrow_mut() = hook,
            }
            if sql == "SHOW PARAMETERS LIKE 'QUOTED_IDENTIFIERS_IGNORE_CASE' IN SESSION" {
                return Ok(vec![vec![
                    Some("QUOTED_IDENTIFIERS_IGNORE_CASE".into()),
                    Some("false".into()),
                ]]);
            }
            if sql.starts_with("SELECT ") {
                return self.snapshot(sql);
            }
            let (text, mut values) = shape(sql);
            assert_eq!(text, "EXECUTE IMMEDIATE ?");
            self.transaction(&values.remove(0))
        }

        /// The revision check, then guards, changes and row counts in order.
        /// Other statements of the block are control flow.
        fn transaction(&self, block: &str) -> Result<Rows> {
            assert!(block.contains("UPDATE _TQ_PUBLISH_LOCK"));
            assert!(block.contains("FROM _TQ_PUBLISH_LOCK"));
            assert!(!block.contains("_TQ_LOCK"));
            let (text, values) = shape(block);
            let mut values = values.into_iter();
            let mut staged = self.rows.borrow().clone();
            let mut count = 0;
            for statement in text.split(';') {
                let s = statement.split_whitespace().collect::<Vec<_>>().join(" ");
                let args: Vec<_> = values.by_ref().take(s.matches('?').count()).collect();
                if let Some(rev) =
                    s.strip_prefix("UPDATE _TQ_PUBLISH_LOCK SET REV=REV+1 WHERE REV=")
                {
                    if rev.parse::<u64>()? != self.rev.get() {
                        let stale = "stale: Snowflake writer advanced revision";
                        return Ok(vec![vec![Some(stale.into())]]);
                    }
                    count = 1;
                } else if let Some(query) = s
                    .strip_prefix("tq_ok := COALESCE((")
                    .and_then(|query| query.strip_suffix("), FALSE)"))
                {
                    if select(&staged, query, args) != [vec![Some("true".to_owned())]] {
                        return Err("tq_rejected".into());
                    }
                } else if let Some(insert) = s.strip_prefix("INSERT INTO _TQ_PUBLISH_REQUESTS (") {
                    let columns = insert.split_once(") VALUES").unwrap().0;
                    let mut row = Row::default();
                    for (name, value) in columns.split(", ").zip(args) {
                        row[column(name)] = value;
                    }
                    staged.push(row);
                    count = 1;
                } else if let Some(update) = s.strip_prefix("UPDATE _TQ_PUBLISH_REQUESTS SET ") {
                    let (set, conditions) = update.split_once(" WHERE ").unwrap();
                    let mut args = args.into_iter();
                    let set: Vec<_> = set
                        .split(", ")
                        .map(|a| (column(a.strip_suffix("=?").unwrap()), args.next().unwrap()))
                        .collect();
                    let filter = conditions_of(conditions, args.collect());
                    count = 0;
                    for row in staged.iter_mut().filter(|row| holds(row, &filter)) {
                        for (c, value) in &set {
                            row[*c] = value.clone();
                        }
                        count += 1;
                    }
                } else if s == "IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN RAISE tq_rejected" {
                    if count != 1 {
                        return Err("tq_rejected".into());
                    }
                } else if s == "COMMIT" {
                    *self.rows.borrow_mut() = staged;
                    self.rev.set(self.rev.get() + 1);
                    if self.lose_reply.get() {
                        return Err("reply lost after the commit".into());
                    }
                    return Ok(vec![vec![Some("committed".into())]]);
                }
            }
            panic!("transaction without COMMIT")
        }
    }

    struct Server {
        store: Rc<Store>,
        project: &'static str,
    }

    impl Server {
        fn db(&self) -> Db {
            let store = Rc::clone(&self.store);
            Db::mock(scope(), Box::new(move |sql| store.run(sql)))
        }

        fn observe(
            &self,
            filter: &str,
            value: &str,
            previous: Option<&str>,
        ) -> Result<(View, Vec<Entry>)> {
            let filter = Filter::parse(self.project, filter, value).unwrap();
            let (db, data) = self
                .db()
                .read_control(|db| Ok(snapshot_sql(&owner(db, self.project), &filter, previous)))?;
            decode(db, self.project, &filter, data)
        }

        fn lookup(&self, id: &str) -> Result<Vec<Entry>> {
            let filter = Filter::Id(id);
            let (_, data) = self
                .db()
                .read_control(|db| Ok(lookup_sql(&owner(db, self.project), &filter)))?;
            entries(data, &filter)
        }

        fn load(&self, filter: &str, value: &str) -> Outcome<(u64, Vec<Entry>)> {
            self.observe(filter, value, None)
                .map(|(view, rows)| (view.rev, rows))
                .map_err(|e| safe(e, UNREADABLE))
        }

        fn put(
            &self,
            insert: bool,
            rev: u64,
            id: &str,
            key: &str,
            state: &str,
            body: &str,
        ) -> Outcome<bool> {
            let change = Change::parse(id, key, state, body).unwrap();
            let result = write(&self.db(), &self.owner(), rev, &change, insert);
            result.map_err(|e| safe(e, UNCONFIRMED))
        }

        fn rev(&self) -> u64 {
            self.load("pending", "").unwrap().0
        }

        fn owner(&self) -> String {
            owner(&self.db(), self.project)
        }
    }

    /// Replace each string literal by `?` and decode the escapes `lit` writes.
    fn shape(sql: &str) -> (String, Vec<String>) {
        let (mut text, mut values) = (String::new(), Vec::new());
        let mut chars = sql.chars();
        while let Some(c) = chars.next() {
            if c != '\'' {
                text.push(c);
                continue;
            }
            let mut value = String::new();
            loop {
                match chars.next().expect("closed literal") {
                    '\\' => value.extend(chars.next()),
                    '\'' if chars.as_str().starts_with('\'') => {
                        chars.next();
                        value.push('\'');
                    }
                    '\'' => break,
                    c => value.push(c),
                }
            }
            text.push('?');
            values.push(value);
        }
        (text, values)
    }

    /// `SELECT <columns or COUNT(*)=0> FROM _TQ_PUBLISH_REQUESTS WHERE ...`.
    fn select(rows: &[Row], query: &str, values: Vec<String>) -> Rows {
        let (columns, conditions) = query
            .strip_prefix("SELECT ")
            .and_then(|query| query.split_once(" FROM _TQ_PUBLISH_REQUESTS WHERE "))
            .unwrap_or_else(|| panic!("unexpected SQL: {query}"));
        let filter = conditions_of(conditions, values);
        let found = rows.iter().filter(|row| holds(row, &filter));
        if let Some(expected) = columns.strip_prefix("COUNT(*)=") {
            return vec![vec![Some(
                (found.count() == expected.parse::<usize>().unwrap()).to_string(),
            )]];
        }
        let columns: Vec<_> = columns.split(", ").map(column).collect();
        found
            .map(|row| columns.iter().map(|&c| Some(row[c].clone())).collect())
            .collect()
    }

    /// `COLUMN=?`, `COLUMN<>?` and `COLUMN IN (?,…)`, joined by AND.
    fn conditions_of(text: &str, values: Vec<String>) -> Vec<(usize, bool, Vec<String>)> {
        let mut values = values.into_iter();
        let mut filter = Vec::new();
        for condition in text.split(" AND ") {
            let (name, negated, n) = match condition.split_once(" IN (") {
                Some((name, list)) => (name, false, list.matches('?').count()),
                None => match condition.strip_suffix("<>?") {
                    Some(name) => (name, true, 1),
                    None => (condition.strip_suffix("=?").unwrap(), false, 1),
                },
            };
            filter.push((column(name), negated, values.by_ref().take(n).collect()));
        }
        filter
    }

    fn holds(row: &Row, filter: &[(usize, bool, Vec<String>)]) -> bool {
        filter
            .iter()
            .all(|(c, negated, values)| values.contains(&row[*c]) != *negated)
    }

    fn column(name: &str) -> usize {
        let position = COLUMNS.iter().position(|column| *column == name);
        position.unwrap_or_else(|| panic!("unknown column {name}"))
    }

    fn scope() -> AccessScope {
        AccessScope {
            connection: "C".into(),
            role: "R".into(),
            policy: "P".into(),
        }
    }

    fn id(n: u8) -> String {
        format!("{n:032x}")
    }

    fn key(n: u8) -> String {
        format!("{n:064x}")
    }

    fn entry(id: &str, key: &str, state: &str, body: &str) -> Entry {
        (id.into(), key.into(), state.into(), body.into())
    }

    #[test]
    fn filters_read_one_revision_of_this_servers_requests() {
        let store = Rc::new(Store::default());
        store.rev.set(7);
        let (mine, theirs) = (store.server(PROJECT), store.server("other"));
        let waiting = entry(&id(3), &key(1), "pending", r#"{"n":3}"#);
        let checking = entry(&id(4), &key(3), "pending", r#"{"n":4}"#);
        let failed = entry(&id(1), &key(1), "failed", "{}");
        let published = entry(&id(2), &key(2), "published", "{}");
        let foreign = entry(&id(5), &key(1), "pending", "{}");
        for row in [&checking, &failed, &waiting, &published] {
            store.seed(&mine.owner(), row.clone());
        }
        store.seed(&theirs.owner(), foreign.clone());
        let pending = vec![waiting.clone(), checking];
        assert_eq!(mine.load("pending", ""), Ok((7, pending)));
        // A key shows its unfinished or published request, never a failed one.
        assert_eq!(mine.load("key", &key(1)), Ok((7, vec![waiting])));
        assert_eq!(mine.load("key", &key(2)), Ok((7, vec![published])));
        // An ID shows its request in any state, but only to its own server.
        assert_eq!(mine.load("id", &id(1)), Ok((7, vec![failed])));
        assert_eq!(mine.load("id", &id(5)), Ok((7, vec![])));
        assert_eq!(theirs.load("pending", ""), Ok((7, vec![foreign])));
    }

    #[test]
    fn a_request_changes_only_while_pending_and_keeps_its_key() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        // A quote and a backslash pass both literal layers unchanged.
        let queued = r#"{"status":"queued","path":"it's C:\\tmp"}"#;
        assert_eq!(
            server.put(true, 0, &id(1), &key(1), "pending", queued),
            Ok(true)
        );
        let request = entry(&id(1), &key(1), "pending", queued);
        assert_eq!(server.load("id", &id(1)), Ok((1, vec![request])));
        let next = r#"{"status":"checking"}"#;
        assert_eq!(
            server.put(false, 1, &id(1), &key(1), "pending", next),
            Ok(true)
        );
        let moved = server.put(false, 2, &id(1), &key(2), "published", "{}");
        assert_eq!(moved, Err(UNCONFIRMED.into()));
        let done = r#"{"status":"published"}"#;
        assert_eq!(
            server.put(false, 2, &id(1), &key(1), "published", done),
            Ok(true)
        );
        // A final request changes neither its state nor its body.
        for state in STATES {
            let change = server.put(false, 3, &id(1), &key(1), state, "{}");
            assert_eq!(change, Err(UNCONFIRMED.into()));
        }
        let published = entry(&id(1), &key(1), "published", done);
        assert_eq!(server.load("key", &key(1)), Ok((3, vec![published])));
    }

    #[test]
    fn a_key_has_one_unfinished_or_published_request_at_most() {
        let store = Rc::new(Store::default());
        let (server, other) = (store.server(PROJECT), store.server("other"));
        let put = |n, state, insert| server.put(insert, server.rev(), &id(n), &key(1), state, "{}");
        let refused = Err(UNCONFIRMED.into());
        assert_eq!(put(1, "pending", true), Ok(true));
        // Neither a second unfinished request nor a published one with a new ID.
        assert_eq!(put(2, "pending", true), refused);
        assert_eq!(put(2, "published", true), refused);
        // Failed requests neither block nor are blocked, and stay failed.
        assert_eq!(put(3, "failed", true), Ok(true));
        assert_eq!(put(1, "failed", false), Ok(true));
        assert_eq!(put(1, "pending", true), refused);
        // A corrected attempt follows a failure under a new ID.
        assert_eq!(put(4, "pending", true), Ok(true));
        assert_eq!(put(4, "published", false), Ok(true));
        // Nothing new is pending after a publication.
        assert_eq!(put(5, "pending", true), refused);
        // Keys of another server are separate.
        let theirs = other.put(true, other.rev(), &id(5), &key(1), "pending", "{}");
        assert_eq!(theirs, Ok(true));
        let published = entry(&id(4), &key(1), "published", "{}");
        assert_eq!(server.load("key", &key(1)), Ok((6, vec![published])));
    }

    #[test]
    fn an_old_revision_is_a_conflict_and_changes_nothing() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        assert_eq!(
            server.put(true, 0, &id(1), &key(1), "pending", "{}"),
            Ok(true)
        );
        let rows = store.rows.borrow().clone();
        // Whether revision 0 would insert, update or refuse.
        assert_eq!(
            server.put(true, 0, &id(2), &key(2), "pending", "{}"),
            Ok(false)
        );
        assert_eq!(
            server.put(false, 0, &id(1), &key(1), "published", "{}"),
            Ok(false)
        );
        assert_eq!(
            server.put(true, 0, &id(3), &key(1), "pending", "{}"),
            Ok(false)
        );
        assert_eq!((store.rev.get(), store.rows.borrow().clone()), (1, rows));
    }

    #[test]
    fn a_lost_confirmation_is_settled_by_a_reload() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        store.lose_reply.set(true);
        let lost = server.put(true, 0, &id(1), &key(1), "pending", "{}");
        assert_eq!(lost, Err(UNCONFIRMED.into()));
        store.lose_reply.set(false);
        // Repeating the change at the same revision cannot apply it twice.
        assert_eq!(
            server.put(true, 0, &id(1), &key(1), "pending", "{}"),
            Ok(false)
        );
        // The reload shows the committed request at the next revision.
        let request = entry(&id(1), &key(1), "pending", "{}");
        assert_eq!(server.load("id", &id(1)), Ok((1, vec![request.clone()])));
        // Repeating it at that revision keeps one request.
        assert_eq!(
            server.put(false, 1, &id(1), &key(1), "pending", "{}"),
            Ok(true)
        );
        assert_eq!(server.load("pending", ""), Ok((2, vec![request])));
    }

    #[test]
    fn of_two_servers_at_one_revision_only_the_first_commits() {
        let store = Rc::new(Store::default());
        let (first, second) = (store.server(PROJECT), store.server(PROJECT));
        // The first commits after the second has checked the queue, before
        // the second's transaction reaches the lock.
        store.before("EXECUTE IMMEDIATE", move |_| {
            assert_eq!(
                first.put(true, 0, &id(1), &key(1), "pending", "{}"),
                Ok(true)
            );
        });
        assert_eq!(
            second.put(true, 0, &id(2), &key(1), "pending", "{}"),
            Ok(false)
        );
        let winner = entry(&id(1), &key(1), "pending", "{}");
        assert_eq!(second.load("key", &key(1)), Ok((1, vec![winner])));
        let retry = second.put(true, 1, &id(2), &key(1), "pending", "{}");
        assert_eq!(retry, Err(UNCONFIRMED.into()));
    }

    #[test]
    fn queue_round_trips_cover_context_and_one_statement_snapshot() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        let owner = server.owner();
        for n in 10..110 {
            store.seed(&owner, entry(&id(n), &key(n), "published", "{}"));
        }
        let other = store.server("other");
        store.seed(&other.owner(), entry(&id(1), &key(1), "failed", "{}"));

        let rounds = |count: usize| {
            let sql = store.sql.take();
            assert_eq!(sql.len(), count);
            assert!(sql[0].starts_with("SHOW PARAMETERS"));
            assert!(sql[1].contains("CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()"));
            if count == 3 {
                assert!(sql[2].starts_with("EXECUTE IMMEDIATE "));
            }
            sql
        };

        // New POST, including the predecessor barrier. The old path performed
        // three opens and separate reads of both keys, the ID and REV twice.
        let (view, rows) = server.observe("key", &key(2), Some(&key(1))).unwrap();
        assert!(!view.refused && rows.is_empty());
        assert_eq!(view.put(&id(2), &key(2), "pending", "{}"), Ok(true));
        let post = rounds(3);
        assert!(post[1].contains("SELECT COUNT(*) FROM _TQ_PUBLISH_REQUESTS"));
        assert!(post[1].contains("AND STATE<>'failed'"));

        // An identical submission is answered by the observed active row.
        let (_, rows) = server.observe("key", &key(2), Some(&key(1))).unwrap();
        assert_eq!(rows, [entry(&id(2), &key(2), "pending", "{}")]);
        rounds(2);

        // A heartbeat reads one request and commits on the very same revision.
        let (view, rows) = server.observe("id", &id(2), None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            view.put(&id(2), &key(2), "pending", r#"{"until":12}"#),
            Ok(true)
        );
        rounds(3);

        // GET uses an ID lookup even for unknown or completed operations.
        for n in [1, 2, 10, 110] {
            let found = server.lookup(&id(n)).unwrap();
            assert_eq!(found.len(), usize::from(n == 2 || n == 10));
            let read = rounds(2);
            assert!(read[1].contains(" AND REQUEST_ID="));
            assert!(!read[1].contains("_TQ_PUBLISH_LOCK"));
        }
    }

    #[test]
    fn predecessor_failure_and_insertion_share_one_revision() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        let (view, _) = server.observe("key", &key(2), Some(&key(1))).unwrap();
        assert!(!view.refused);
        // A rejection became durable between the read and the insert.
        assert_eq!(
            server.put(true, 0, &id(1), &key(1), "failed", "{}"),
            Ok(true)
        );
        assert_eq!(view.put(&id(2), &key(2), "pending", "{}"), Ok(false));
        let (next, rows) = server.observe("key", &key(2), Some(&key(1))).unwrap();
        assert!(next.refused && rows.is_empty());
        assert_eq!(next.rev, 1);
        assert_eq!(
            next.put(&id(2), &key(2), "pending", r#"{"after":[1]}"#),
            Ok(true)
        );
        assert_eq!(
            server.lookup(&id(2)).unwrap(),
            [entry(&id(2), &key(2), "pending", r#"{"after":[1]}"#)]
        );
    }

    #[test]
    fn missing_or_ambiguous_revision_and_null_requests_are_not_empty_queues() {
        let server = Rc::new(Store::default()).server(PROJECT);
        let mut row = vec![None; 8];
        row[0] = Some("7".into());
        row[1] = Some("1".into());
        row[2] = Some("0".into());
        let check = |data| decode(server.db(), PROJECT, &Filter::Pending, data).is_ok();
        assert!(check(vec![row.clone()]));
        assert!(!check(vec![]));
        assert!(!check(vec![row.clone(), row.clone()]));
        for field in 0..8 {
            let mut bad = row.clone();
            bad[field] = match field {
                1 => Some("2".into()),
                0 | 2 => None,
                _ => Some("1".into()),
            };
            assert!(!check(vec![bad]), "column {field}");
        }
    }

    #[test]
    fn transaction_guards_refuse_rows_written_without_the_revision() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        let unconfirmed: Outcome<bool> = Err(UNCONFIRMED.into());
        assert_eq!(
            server.put(true, 0, &id(1), &key(1), "pending", "{}"),
            Ok(true)
        );
        // Another request for the key appears behind the protocol's back.
        store.sneak(server.owner(), entry(&id(9), &key(2), "pending", "{}"));
        assert_eq!(
            server.put(true, 1, &id(2), &key(2), "pending", "{}"),
            unconfirmed
        );
        // So does a request with the same ID.
        store.sneak(server.owner(), entry(&id(3), &key(3), "failed", "{}"));
        assert_eq!(
            server.put(true, 1, &id(3), &key(3), "failed", "{}"),
            unconfirmed
        );
        // A pending request finishes behind the protocol's back.
        let fail = |s: &Store| s.rows.borrow_mut()[0][3] = "failed".into();
        store.before("EXECUTE IMMEDIATE", fail);
        let publish = server.put(false, 1, &id(1), &key(1), "published", "{}");
        assert_eq!(publish, unconfirmed);
        assert_eq!(store.rev.get(), 1);
        assert_eq!(server.load("id", &id(2)), Ok((1, vec![])));
    }

    #[test]
    fn malformed_rows_fail_reads_and_writes() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        let owner = server.owner();
        let seed = |id: &str, k, state| store.seed(&owner, entry(id, &key(k), state, "{}"));
        seed(&id(1), 1, "pending");
        seed(&id(2), 1, "pending");
        assert_eq!(server.load("key", &key(1)), Err(MALFORMED.into()));
        assert_eq!(server.load("pending", ""), Err(MALFORMED.into()));
        let second = server.put(true, 0, &id(3), &key(1), "pending", "{}");
        assert_eq!(second, Err(UNCONFIRMED.into()));
        store.rows.borrow_mut().clear();
        seed(&id(1), 1, "pending");
        seed(&id(1), 2, "failed");
        seed(&"A".repeat(32), 3, "pending");
        seed(&id(4), 4, "queued");
        assert_eq!(server.load("id", &id(1)), Err(MALFORMED.into()));
        let duplicate = server.put(false, 0, &id(1), &key(1), "failed", "{}");
        assert_eq!(duplicate, Err(UNCONFIRMED.into()));
        assert_eq!(server.load("pending", ""), Err(MALFORMED.into()));
        assert_eq!(server.load("id", &id(4)), Err(MALFORMED.into()));
    }

    #[test]
    fn invalid_requests_fail_before_connecting() {
        let scope = scope();
        let filters = [
            ("id", "A".repeat(32)),
            ("id", key(1)),
            ("key", id(1)),
            ("pending", "x".into()),
            ("state", String::new()),
        ];
        for (filter, value) in &filters {
            assert_eq!(
                observe(&scope, PROJECT, filter, value, None).err(),
                Some(INVALID.into())
            );
        }
        assert_eq!(
            observe(&scope, " ", "pending", "", None).err(),
            Some(INVALID.into())
        );
        assert_eq!(
            observe(&scope, PROJECT, "key", &key(1), Some("bad")).err(),
            Some(INVALID.into())
        );
        assert_eq!(
            observe(&scope, PROJECT, "pending", "", Some(&key(1))).err(),
            Some(INVALID.into())
        );
        assert_eq!(lookup(&scope, PROJECT, "bad"), Err(INVALID.into()));
        let quoted = format!("{}'", &key(1)[1..]);
        let changes = [
            (PROJECT, "A".repeat(32), key(1), "pending", "{}"),
            (PROJECT, id(1), quoted, "pending", "{}"),
            (PROJECT, id(1), key(1), "queued", "{}"),
            (PROJECT, id(1), key(1), "pending", "{"),
            ("", id(1), key(1), "pending", "{}"),
        ];
        for (project, i, k, state, body) in &changes {
            let change = update(&scope, project, 1, i, k, state, body);
            assert_eq!(change, Err(INVALID.into()));
        }
    }
}
