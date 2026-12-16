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
const REJECTED: &str = "server: Snowflake publication queue refused the change";
const CHANGED: &str = "stale: Snowflake publication queue changed during the read";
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

fn revision(db: &Db) -> Result<u64> {
    let rows = db.query("SELECT REV FROM _TQ_PUBLISH_LOCK LIMIT 2")?;
    match rows.as_slice() {
        [row] => match row.as_slice() {
            [Some(rev)] => Ok(rev.parse()?),
            _ => Err(MALFORMED.into()),
        },
        _ => Err(MALFORMED.into()),
    }
}

pub(crate) fn refused(
    scope: &AccessScope,
    project: &str,
    key: &str,
) -> std::result::Result<bool, String> {
    if !lower_hex(key, 64) || project.trim().is_empty() {
        return Err(INVALID.into());
    }
    open(scope).and_then(|db|{
        let result=db.query(&format!(
            "SELECT 1 FROM _TQ_PUBLISH_REQUESTS WHERE OWNER_ID={} AND REQUEST_KEY={} AND STATE='failed' LIMIT 1",
            lit(&owner(&db,project)),lit(key)
        ))?;
        Ok(!result.is_empty())
    }).map_err(|e|safe(e,UNREADABLE))
}

/// A poll needs just one statement snapshot. No CAS follows this read.
pub(crate) fn lookup(
    scope: &AccessScope,
    project: &str,
    id: &str,
) -> std::result::Result<Vec<Entry>, String> {
    let filter = Filter::parse(project, "id", id).ok_or(INVALID)?;
    open(scope)
        .and_then(|db| rows(&db, &owner(&db, project), &filter))
        .map_err(|e| safe(e, UNREADABLE))
}

/// Read this server's requests at one revision of the shared queue lock.
/// `filter` is `id` (that request in any state), `key` (its `pending` or
/// `published` request) or `pending` with an empty `value`. Rows are
/// `(id, key, state, body)` in ID order.
pub(crate) fn load(
    scope: &AccessScope,
    project: &str,
    filter: &str,
    value: &str,
) -> std::result::Result<(u64, Vec<(String, String, String, String)>), String> {
    let filter = Filter::parse(project, filter, value).ok_or(INVALID)?;
    open(scope)
        .and_then(|db| {
            // A concurrent claim or enqueue can advance the revision while
            // reading. Retry a torn read without re-opening the session.
            for _ in 0..3 {
                match read(&db, project, &filter) {
                    Err(e) if e.to_string() == CHANGED => continue,
                    result => return result,
                }
            }
            Err(CHANGED.into())
        })
        .map_err(|e| safe(e, UNREADABLE))
}

/// Insert a request, or change this server's `pending` request with the same
/// key, at revision `rev` only. `false` is a revision conflict with nothing
/// written. After an error other than an invalid or refused change, load
/// again before retrying: the change may have committed unconfirmed.
pub(crate) fn put(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    id: &str,
    key: &str,
    state: &str,
    body: &str,
) -> std::result::Result<bool, String> {
    let change = Change::parse(project, id, key, state, body).ok_or(INVALID)?;
    open(scope)
        .and_then(|db| write(&db, project, rev, &change))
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
    fn parse(
        project: &str,
        id: &'a str,
        key: &'a str,
        state: &'a str,
        body: &'a str,
    ) -> Option<Self> {
        let valid = !project.trim().is_empty()
            && lower_hex(id, 32)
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

fn read(db: &Db, project: &str, filter: &Filter) -> Result<(u64, Vec<Entry>)> {
    let owner = owner(db, project);
    let rev = revision(db)?;
    let entries = rows(db, &owner, filter)?;
    if revision(db)? != rev {
        return Err(CHANGED.into());
    }
    Ok((rev, entries))
}

/// Choose an insert or an update from rows read outside the transaction.
/// They may show a later revision: the transaction then fails its revision
/// check, and a refusal is confirmed at `rev` first.
fn write(db: &Db, project: &str, rev: u64, change: &Change) -> Result<bool> {
    let owner = owner(db, project);
    let update = match rows(db, &owner, &Filter::Id(change.id))?.as_slice() {
        [] => false,
        [(_, key, state, _)] if key == change.key && state == "pending" => true,
        _ => return refuse(db, rev),
    };
    let active = change.state != "failed";
    if active && !update && !rows(db, &owner, &Filter::Key(change.key))?.is_empty() {
        return refuse(db, rev);
    }
    let (owner, id, key) = (lit(&owner), lit(change.id), lit(change.key));
    let (state, body) = (lit(change.state), lit(change.body));
    let mut p = Program::default();
    if active {
        p.require(format!(
            "SELECT COUNT(*)=0 FROM _TQ_PUBLISH_REQUESTS WHERE OWNER_ID={owner} \
             AND REQUEST_KEY={key} AND STATE<>'failed' AND REQUEST_ID<>{id}"
        ));
    }
    if update {
        p.dml(format!(
            "UPDATE _TQ_PUBLISH_REQUESTS SET STATE={state}, BODY={body} \
             WHERE OWNER_ID={owner} AND REQUEST_ID={id} AND REQUEST_KEY={key} AND STATE='pending'"
        ));
    } else {
        p.require(format!(
            "SELECT COUNT(*)=0 FROM _TQ_PUBLISH_REQUESTS \
             WHERE OWNER_ID={owner} AND REQUEST_ID={id}"
        ));
        p.dml(format!(
            "INSERT INTO _TQ_PUBLISH_REQUESTS (OWNER_ID, REQUEST_ID, REQUEST_KEY, STATE, BODY) \
             VALUES ({owner}, {id}, {key}, {state}, {body})"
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
fn rows(db: &Db, owner: &str, filter: &Filter) -> Result<Vec<Entry>> {
    let sql = format!(
        "SELECT REQUEST_ID, REQUEST_KEY, STATE, BODY FROM _TQ_PUBLISH_REQUESTS \
         WHERE OWNER_ID={} AND {}",
        lit(owner),
        filter.sql()
    );
    let (mut ids, mut active) = (BTreeSet::new(), BTreeSet::new());
    let mut entries = Vec::new();
    for row in db.query(&sql)? {
        let Ok([Some(id), Some(key), Some(state), Some(body)]) = <[_; 4]>::try_from(row) else {
            return Err(MALFORMED.into());
        };
        if !lower_hex(&id, 32)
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

/// A refusal holds only at the caller's revision. Otherwise it is a conflict.
fn refuse(db: &Db, rev: u64) -> Result<bool> {
    if revision(db)? == rev {
        return Err(REJECTED.into());
    }
    Ok(false)
}

/// Keep this module's diagnostics. Other errors may describe the connection.
fn safe(error: Box<dyn std::error::Error>, fallback: &str) -> String {
    let message = error.to_string();
    if [MALFORMED, REJECTED, CHANGED].contains(&message.as_str()) {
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
    }

    impl Store {
        fn server(self: &Rc<Self>, project: &'static str) -> Server {
            let store = Rc::clone(self);
            let db = Db::mock(scope(), Box::new(move |sql| store.run(sql)));
            Server { db, project }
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

        fn run(&self, sql: &str) -> Result<Rows> {
            match self.hook.take() {
                Some((prefix, hook)) if sql.starts_with(prefix) => hook(self),
                hook => *self.hook.borrow_mut() = hook,
            }
            if sql == "SELECT REV FROM _TQ_PUBLISH_LOCK LIMIT 2" {
                let rev = Some(self.rev.get().to_string());
                return Ok(vec![vec![rev]]);
            }
            let (text, mut values) = shape(sql);
            if text == "EXECUTE IMMEDIATE ?" {
                return self.transaction(&values.remove(0));
            }
            Ok(select(&self.rows.borrow(), &text, values))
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

    /// The public functions without `open`, on one local transport.
    struct Server {
        db: Db,
        project: &'static str,
    }

    impl Server {
        fn load(&self, filter: &str, value: &str) -> Outcome<(u64, Vec<Entry>)> {
            let filter = Filter::parse(self.project, filter, value).unwrap();
            let result = read(&self.db, self.project, &filter);
            result.map_err(|e| safe(e, UNREADABLE))
        }

        fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Outcome<bool> {
            let change = Change::parse(self.project, id, key, state, body).unwrap();
            let result = write(&self.db, self.project, rev, &change);
            result.map_err(|e| safe(e, UNCONFIRMED))
        }

        fn rev(&self) -> u64 {
            self.load("pending", "").unwrap().0
        }

        fn owner(&self) -> String {
            owner(&self.db, self.project)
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
        if columns == "COUNT(*)=0" {
            return vec![vec![Some((found.count() == 0).to_string())]];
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
        assert_eq!(server.put(0, &id(1), &key(1), "pending", queued), Ok(true));
        let request = entry(&id(1), &key(1), "pending", queued);
        assert_eq!(server.load("id", &id(1)), Ok((1, vec![request])));
        let next = r#"{"status":"checking"}"#;
        assert_eq!(server.put(1, &id(1), &key(1), "pending", next), Ok(true));
        let moved = server.put(2, &id(1), &key(2), "published", "{}");
        assert_eq!(moved, Err(REJECTED.into()));
        let done = r#"{"status":"published"}"#;
        assert_eq!(server.put(2, &id(1), &key(1), "published", done), Ok(true));
        // A final request changes neither its state nor its body.
        for state in STATES {
            let change = server.put(3, &id(1), &key(1), state, "{}");
            assert_eq!(change, Err(REJECTED.into()));
        }
        let published = entry(&id(1), &key(1), "published", done);
        assert_eq!(server.load("key", &key(1)), Ok((3, vec![published])));
    }

    #[test]
    fn a_key_has_one_unfinished_or_published_request_at_most() {
        let store = Rc::new(Store::default());
        let (server, other) = (store.server(PROJECT), store.server("other"));
        let put = |n, state| server.put(server.rev(), &id(n), &key(1), state, "{}");
        let refused = Err(REJECTED.into());
        assert_eq!(put(1, "pending"), Ok(true));
        // Neither a second unfinished request nor a published one with a new ID.
        assert_eq!(put(2, "pending"), refused);
        assert_eq!(put(2, "published"), refused);
        // Failed requests neither block nor are blocked, and stay failed.
        assert_eq!(put(3, "failed"), Ok(true));
        assert_eq!(put(1, "failed"), Ok(true));
        assert_eq!(put(1, "pending"), refused);
        // A corrected attempt follows a failure under a new ID.
        assert_eq!(put(4, "pending"), Ok(true));
        assert_eq!(put(4, "published"), Ok(true));
        // Nothing new is pending after a publication.
        assert_eq!(put(5, "pending"), refused);
        // Keys of another server are separate.
        let theirs = other.put(other.rev(), &id(5), &key(1), "pending", "{}");
        assert_eq!(theirs, Ok(true));
        let published = entry(&id(4), &key(1), "published", "{}");
        assert_eq!(server.load("key", &key(1)), Ok((6, vec![published])));
    }

    #[test]
    fn an_old_revision_is_a_conflict_and_changes_nothing() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        assert_eq!(server.put(0, &id(1), &key(1), "pending", "{}"), Ok(true));
        let rows = store.rows.borrow().clone();
        // Whether revision 0 would insert, update or refuse.
        assert_eq!(server.put(0, &id(2), &key(2), "pending", "{}"), Ok(false));
        assert_eq!(server.put(0, &id(1), &key(1), "published", "{}"), Ok(false));
        assert_eq!(server.put(0, &id(3), &key(1), "pending", "{}"), Ok(false));
        assert_eq!((store.rev.get(), store.rows.borrow().clone()), (1, rows));
    }

    #[test]
    fn a_lost_confirmation_is_settled_by_a_reload() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        store.lose_reply.set(true);
        let lost = server.put(0, &id(1), &key(1), "pending", "{}");
        assert_eq!(lost, Err(UNCONFIRMED.into()));
        store.lose_reply.set(false);
        // Repeating the change at the same revision cannot apply it twice.
        assert_eq!(server.put(0, &id(1), &key(1), "pending", "{}"), Ok(false));
        // The reload shows the committed request at the next revision.
        let request = entry(&id(1), &key(1), "pending", "{}");
        assert_eq!(server.load("id", &id(1)), Ok((1, vec![request.clone()])));
        // Repeating it at that revision keeps one request.
        assert_eq!(server.put(1, &id(1), &key(1), "pending", "{}"), Ok(true));
        assert_eq!(server.load("pending", ""), Ok((2, vec![request])));
    }

    #[test]
    fn of_two_servers_at_one_revision_only_the_first_commits() {
        let store = Rc::new(Store::default());
        let (first, second) = (store.server(PROJECT), store.server(PROJECT));
        // The first commits after the second has checked the queue, before
        // the second's transaction reaches the lock.
        store.before("EXECUTE IMMEDIATE", move |_| {
            assert_eq!(first.put(0, &id(1), &key(1), "pending", "{}"), Ok(true));
        });
        assert_eq!(second.put(0, &id(2), &key(1), "pending", "{}"), Ok(false));
        let winner = entry(&id(1), &key(1), "pending", "{}");
        assert_eq!(second.load("key", &key(1)), Ok((1, vec![winner])));
        let retry = second.put(1, &id(2), &key(1), "pending", "{}");
        assert_eq!(retry, Err(REJECTED.into()));
    }

    #[test]
    fn a_read_across_a_commit_is_stale() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        // Another writer commits while the rows are read.
        store.before("SELECT REQUEST_ID", |s| s.rev.set(s.rev.get() + 1));
        assert_eq!(server.load("pending", ""), Err(CHANGED.into()));
        assert_eq!(server.load("pending", ""), Ok((1, vec![])));
    }

    #[test]
    fn transaction_guards_refuse_rows_written_without_the_revision() {
        let store = Rc::new(Store::default());
        let server = store.server(PROJECT);
        let unconfirmed: Outcome<bool> = Err(UNCONFIRMED.into());
        assert_eq!(server.put(0, &id(1), &key(1), "pending", "{}"), Ok(true));
        // Another request for the key appears behind the protocol's back.
        store.sneak(server.owner(), entry(&id(9), &key(2), "pending", "{}"));
        assert_eq!(server.put(1, &id(2), &key(2), "pending", "{}"), unconfirmed);
        // So does a request with the same ID.
        store.sneak(server.owner(), entry(&id(3), &key(3), "failed", "{}"));
        assert_eq!(server.put(1, &id(3), &key(3), "failed", "{}"), unconfirmed);
        // A pending request finishes behind the protocol's back.
        let fail = |s: &Store| s.rows.borrow_mut()[0][3] = "failed".into();
        store.before("EXECUTE IMMEDIATE", fail);
        let publish = server.put(1, &id(1), &key(1), "published", "{}");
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
        let second = server.put(0, &id(3), &key(1), "pending", "{}");
        assert_eq!(second, Err(MALFORMED.into()));
        store.rows.borrow_mut().clear();
        seed(&id(1), 1, "pending");
        seed(&id(1), 2, "failed");
        seed(&"A".repeat(32), 3, "pending");
        seed(&id(4), 4, "queued");
        assert_eq!(server.load("id", &id(1)), Err(MALFORMED.into()));
        let duplicate = server.put(0, &id(1), &key(1), "failed", "{}");
        assert_eq!(duplicate, Err(MALFORMED.into()));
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
            assert_eq!(load(&scope, PROJECT, filter, value), Err(INVALID.into()));
        }
        assert_eq!(load(&scope, " ", "pending", ""), Err(INVALID.into()));
        let quoted = format!("{}'", &key(1)[1..]);
        let changes = [
            (PROJECT, "A".repeat(32), key(1), "pending", "{}"),
            (PROJECT, id(1), quoted, "pending", "{}"),
            (PROJECT, id(1), key(1), "queued", "{}"),
            (PROJECT, id(1), key(1), "pending", "{"),
            ("", id(1), key(1), "pending", "{}"),
        ];
        for (project, i, k, state, body) in &changes {
            let change = put(&scope, project, 1, i, k, state, body);
            assert_eq!(change, Err(INVALID.into()));
        }
    }
}
