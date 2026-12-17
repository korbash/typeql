//! Consumer-owned SQLite executor. Only protocol metadata and bounded check
//! diagnostics cross the process boundary. All data operations stay in SQLite.
//! Build with cargo build --manifest-path app/Cargo.toml --example refresh_sqlite.
mod discovery;
#[path = "../support/history_hash.rs"]
mod history_hash;
mod jobs;
mod pins;
mod publication;
mod release;
mod schema_approvals;
mod states;
mod storage;
#[cfg(test)]
mod tests;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, io};
use typeql_protocol::refresh::*;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run_stdio() -> Result<()> {
    let output = (|| -> Result<_> {
        let request = serde_json::from_reader(io::stdin().lock())?;
        let settings = Settings::load()?;
        let mut response = settings.run(request)?;
        // Simulate process loss after commit, before any response reaches
        // the CLI. The longer outage also interrupts its immediate lookup.
        match (&mut response, settings.fail.as_deref()) {
            (AdapterResponse::Published(_), Some("after_commit" | "after_commit_offline"))
            | (AdapterResponse::Recovered { .. }, Some("after_commit_offline")) => {
                std::process::exit(1)
            }
            // A complete, inconsistent reply must fail strict acceptance
            // even though the committed receipt could be looked up.
            (AdapterResponse::Published(r), Some("wrong_receipt")) => r.plan_id.clear(),
            _ => {}
        }
        Ok(response)
    })()
    .unwrap_or_else(|error| {
        // Keep driver messages, SQL text, configuration and paths local.
        let text = error.to_string();
        let message = if ["check: ", "registry: ", "refresh: ", "stale: "]
            .iter()
            .any(|prefix| text.starts_with(prefix))
        {
            text.chars()
                .filter(|c| !c.is_control())
                .take(1024)
                .collect()
        } else {
            "refresh: SQLite execution failed".to_owned()
        };
        AdapterResponse::Error(message)
    });
    serde_json::to_writer(io::stdout().lock(), &output)?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Settings {
    pub(crate) path: PathBuf,
    pub(crate) raw: Option<PathBuf>,
    pub(crate) approvals: Option<PathBuf>,
    pub(crate) registry: Address,
    pub(crate) paused_at: Option<Position>,
    pub(crate) scope: AccessScope,
    pub(crate) fail: Option<String>,
    pub(crate) coordinated: bool,
}

impl Settings {
    pub fn load() -> Result<Self> {
        Self::at(
            env::var_os("TYPEQL_REFRESH_SQLITE")
                .ok_or("refresh: missing SQLite destination")?
                .into(),
        )
    }

    pub fn server(path: &Path, scope: &AccessScope) -> std::result::Result<Self, String> {
        let mut settings = Self::at(path.to_owned()).map_err(|error| error.to_string())?;
        if env::var_os("TYPEQL_REFRESH_SCOPE").is_some() && &settings.scope != scope {
            return Err("server: SQLite scope differs from configured scope".into());
        }
        settings.scope = scope.clone();
        settings.fail = None;
        Ok(settings)
    }

    fn at(path: PathBuf) -> Result<Self> {
        let registry = env::var("TYPEQL_REFRESH_BATCHES").unwrap_or_else(|_| "raw.BATCHES".into());
        let (database, table) = registry
            .split_once('.')
            .ok_or("refresh: expected registry database.table")?;
        Ok(Self {
            paused_at: env::var("TYPEQL_REFRESH_PAUSED_AT")
                .ok()
                .and_then(|value| serde_json::from_str(&value).ok()),
            path,
            raw: env::var_os("TYPEQL_REFRESH_RAW").map(Into::into),
            // A committed run is replayable without the supplier or the
            // approvals file. Open it only for pending schema transitions.
            approvals: env::var_os("TYPEQL_REFRESH_SCHEMA_APPROVALS").map(Into::into),
            registry: Address {
                database: database.into(),
                table: table.into(),
            },
            scope: match env::var("TYPEQL_REFRESH_SCOPE") {
                Ok(value) => serde_json::from_str(&value)?,
                Err(env::VarError::NotPresent) => AccessScope {
                    connection: "sqlite".into(),
                    role: "writer".into(),
                    policy: "all".into(),
                },
                Err(e) => return Err(e.into()),
            },
            fail: env::var("TYPEQL_REFRESH_FAIL").ok(),
            coordinated: env::var("TYPEQL_REFRESH_DELIVERY").as_deref() == Ok("coordinated"),
        })
    }

    fn fail_at(&self, phase: &str) -> Result<()> {
        if self.fail.as_deref() == Some(phase) {
            return Err(format!("refresh: interrupted {phase}").into());
        }
        Ok(())
    }

    fn recover(&self, lookup: RecoveryRequest) -> Result<AdapterResponse> {
        if !matches!(lookup.version, VERSION | HISTORY_VERSION)
            || lookup.scope != self.scope
            || lookup.dialect != "sqlite"
        {
            return Err("refresh: SQLite recovery version, scope or dialect mismatch".into());
        }
        // No initialization, source connection, or current head required.
        // Both records are from the same commit, even if the target has
        // since advanced or switched generations.
        let missing = "refresh: no committed run for the requested plan";
        if !self.path.try_exists()? {
            return Err(missing.into());
        }
        let db =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.execute_batch("PRAGMA trusted_schema = OFF")?;
        if !storage::exists(&db, "main", "_tq_runs")? {
            return Err(missing.into());
        }
        let (plan, receipt): (String, String) = db
            .query_row(
                "SELECT plan, receipt FROM main._tq_runs WHERE plan_id=?",
                [&lookup.plan_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(missing)?;
        let plan = serde_json::from_str(&plan)?;
        let receipt = serde_json::from_str(&receipt)?;
        lookup
            .accept(&plan, &receipt)
            .map_err(|_| "refresh: saved plan or receipt does not match the requested run")?;
        Ok(AdapterResponse::Recovered {
            plan: Box::new(plan),
            receipt,
        })
    }

    pub fn run(&self, request: AdapterRequest) -> Result<AdapterResponse> {
        let (plan, execute) = match request {
            AdapterRequest::Discover(plan) => (plan, false),
            AdapterRequest::Execute(plan) => (plan, true),
            AdapterRequest::Recover(lookup) => return self.recover(lookup),
            AdapterRequest::InspectRelease(request) => return self.inspect_release(request),
        };
        plan.validate()?;
        if plan.request.scope.as_ref() != Some(&self.scope) || plan.request.dialect != "sqlite" {
            return Err("refresh: SQLite scope or dialect mismatch".into());
        }
        if execute != plan.request.discovery.is_some() || (execute && !plan.action.executable()) {
            return Err("refresh: expected static discovery or executable bound plan".into());
        }
        let d = &plan.definition;
        storage::validate(d)?;
        let writing_source = execute
            && plan
                .request
                .discovery
                .as_ref()
                .and_then(|b| b.history.as_ref())
                .is_some_and(|h| !h.batches.is_empty());
        let mut db = if writing_source {
            self.coordinator()?
        } else {
            connection()?
        };
        let control = env::var_os("TYPEQL_SERVER_JOURNAL").map(PathBuf::from);
        let destination = if execute && control.is_some() {
            sqlite_uri(&self.path, "rw")?
        } else if !execute && !self.path.try_exists()? {
            ":memory:".to_owned()
        } else if execute {
            std::path::absolute(&self.path)?
                .to_str()
                .ok_or("invalid path")?
                .to_owned()
        } else {
            read_only(&self.path)?
        };
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![destination, d.address.database],
        )?;
        // A lost response must be recoverable even after the supplier has
        // gone offline. Check again under the write lock to cover races.
        if execute && storage::exists(&db, &d.address.database, "_tq_runs")? {
            if let Some(saved) = storage::replay(&db, d, &plan.plan_id)? {
                plan.accept(&saved)?;
                return Ok(AdapterResponse::Published(saved));
            }
        }
        if let Some(input) = &d.input {
            if !input.database.eq_ignore_ascii_case(&self.registry.database)
                || input.database.eq_ignore_ascii_case(&d.address.database)
            {
                return Err(
                    "refresh: raw input and registry must share a separate database".into(),
                );
            }
            let raw = self
                .raw
                .as_deref()
                .ok_or("refresh: missing SQLite source")?;
            if self.path.try_exists()? && raw.canonicalize()? == self.path.canonicalize()? {
                return Err("refresh: raw and managed SQLite files must be separate".into());
            }
            db.execute(
                "ATTACH DATABASE ? AS ?",
                params![
                    sqlite_uri(raw, if writing_source { "rw" } else { "ro" })?,
                    input.database
                ],
            )?;
        }
        if writing_source {
            self.check_atomic(&db, d)?;
            db.set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
                false,
            )?;
        }
        if !execute {
            let tx = db.transaction()?;
            let discovered = match pins::discover(&tx, &plan, self, now()?.as_secs()) {
                Ok(discovered) => discovered,
                Err(error) => {
                    // This signal is valid only on the read-only proposal.
                    // Refusing a recheck inside Execute aborts the transaction.
                    if plan.read_strategy == ReadStrategy::Managed {
                        if let Some(&reason) = error.downcast_ref::<InputIssue>() {
                            return Ok(AdapterResponse::Unavailable {
                                plan_id: plan.plan_id,
                                scope: self.scope.clone(),
                                reason,
                            });
                        }
                    }
                    return Err(error);
                }
            };
            plan.accept_discovery(&discovered)
                .map_err(|why| format!("registry: {why}"))?;
            return Ok(AdapterResponse::Discovered(discovered));
        }

        // Acquire the writer reservation BEFORE rechecking the predecessor.
        // Another process either replays the saved receipt or must replan.
        let start = Instant::now();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::server::check_writer(
            &tx,
            &plan,
            control.as_deref(),
            env::var("TYPEQL_SERVER_TICKET").ok().as_deref(),
        )?;
        storage::initialize(&tx, d)?;
        if let Some(saved) = storage::replay(&tx, d, &plan.plan_id)? {
            plan.accept(&saved)?;
            return Ok(AdapterResponse::Published(saved));
        }
        let bound = plan.request.discovery.as_ref().unwrap();
        let current = pins::discover(&tx, &plan, self, bound.now)?;
        if current.history != bound.history
            || d.schema_changes(&current, &plan.request.dialect)? != plan.schema_changes
        {
            return Err("stale: input schemas or approvals changed, replan".into());
        }
        if current.pin != bound.pin
            || current.intervals != bound.intervals
            || current.previous != bound.previous
        {
            return Err("stale: inputs or predecessor changed, replan".into());
        }
        let receipt = self.accept_in_transaction(&tx, &plan, start)?;
        if writing_source {
            let input = &bound.intervals[0];
            let removed = tx.execute(
                &format!(
                    "DELETE FROM {}._TQ_DRAFTS WHERE source=? AND batch_id>? AND batch_id<=?",
                    quote(&self.registry.database)
                ),
                params![
                    input.to.address.scan(),
                    input.from.as_ref().map_or(0, |p| p.version),
                    input.to.version
                ],
            )?;
            if removed != input.batches.len() {
                return Err("registry: changed draft requests".into());
            }
        }
        tx.commit()?;
        Ok(AdapterResponse::Published(receipt))
    }
    fn accept_in_transaction(
        &self,
        tx: &Connection,
        plan: &RefreshPlan,
        start: Instant,
    ) -> Result<RefreshReceipt> {
        let bound = plan
            .request
            .discovery
            .as_ref()
            .ok_or("missing acceptance cut")?;
        self.fail_at("before_prepare")?;
        let receipt = self.apply(tx, plan, bound, start)?;
        plan.accept(&receipt)?;
        self.record_batches(tx, bound)?;
        storage::save(tx, plan, &receipt)?;
        self.fail_at("before_commit")?;
        schema_approvals::recheck(self, bound)?;
        plan.check_freshness(now()?.as_secs())?;
        Ok(receipt)
    }
    fn apply(
        &self,
        db: &Connection,
        plan: &RefreshPlan,
        bound: &Discovery,
        start: Instant,
    ) -> Result<RefreshReceipt> {
        let d = &plan.definition;
        let predecessor = bound.previous.as_ref().map(|r| r.publication.clone());
        let mut publication = match &predecessor {
            Some(p) if plan.action != Action::Reset => p.clone(),
            _ => Position {
                address: d.address.clone(),
                generation: uuid::Uuid::new_v4().to_string(),
                version: 0,
            },
        };
        if plan.action != Action::Verify {
            publication.version = publication
                .version
                .checked_add(1)
                .ok_or("refresh: version overflow")?;
        }
        let mut counters = Counters::default();
        for batch in bound.intervals.iter().flat_map(|i| &i.batches) {
            counters.operations = counters
                .operations
                .checked_add(batch.rows)
                .ok_or("refresh: operation count overflow")?;
        }
        counters.rows_before = if plan.action == Action::Reset && d.history.is_none() {
            0
        } else {
            bound.previous.as_ref().map_or(0, |r| r.counters.rows_after)
        };
        counters.rows_after = counters.rows_before;
        let results = if plan.action == Action::Verify && plan.jobs.is_empty() {
            vec![]
        } else {
            storage::prepare(
                db,
                d,
                bound.previous.as_ref(),
                plan.action,
                &plan.migration.copies,
            )?;
            if plan.action == Action::Incremental {
                for input in bound
                    .intervals
                    .iter()
                    .filter(|i| i.history && i.definition.is_some())
                {
                    storage::prior_input(db, input)?;
                }
            }
            let placeholders = storage::empty_checks(db, plan)?;
            let results = jobs::run(db, plan, bound, self)?;
            for name in placeholders {
                db.execute(&format!("DROP TABLE {name}"), [])?;
            }
            if plan.action != Action::Verify {
                jobs::publish(db, d, publication.version, &mut counters)?;
            }
            if matches!(plan.action, Action::Full | Action::Initial | Action::Reset)
                && d.input.is_none()
                && counters.written != counters.rows_after
            {
                return Err("refresh: incomplete full patch".into());
            }
            results
        };
        let positions: Vec<_> = bound.intervals.iter().map(|i| i.to.clone()).collect();
        let mut ancestors = BTreeMap::new();
        for p in bound.intervals.iter().flat_map(|i| &i.ancestors) {
            if !positions.contains(p) {
                ancestors.insert(&p.address, p.clone());
            }
        }
        counters.duration_ms = start.elapsed().as_millis().try_into()?;
        Ok(RefreshReceipt {
            version: plan.version,
            history: plan.history_evidence()?,
            plan_id: plan.plan_id.clone(),
            scope: self.scope.clone(),
            definition: d.clone(),
            read_equations: plan.read_equations.clone(),
            order_independent: plan.order_independent,
            predecessor,
            publication,
            positions,
            ancestors: ancestors.into_values().collect(),
            breaking: bound.intervals.iter().any(|i| i.breaking),
            completed_at: now()?.as_secs(),
            counters,
            results,
        })
    }
}

fn connection() -> Result<Connection> {
    configure(Connection::open_in_memory()?)
}

fn configure(db: Connection) -> Result<Connection> {
    use rusqlite::config::DbConfig;
    // Never reinterpret a missing double-quoted identifier as a value.
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false)?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.execute_batch("PRAGMA trusted_schema = OFF")?;
    Ok(db)
}

fn now() -> Result<Duration> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?)
}

// URI mode=ro prevents an absent input from becoming an empty SQLite file.
fn read_only(path: &Path) -> Result<String> {
    sqlite_uri(path, "ro")
}

fn sqlite_uri(path: &Path, mode: &str) -> Result<String> {
    let absolute = path.canonicalize()?;
    let file = absolute
        .to_str()
        .ok_or("invalid path")?
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    Ok(format!("file:{file}?mode={mode}"))
}
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
fn table(a: &Address) -> String {
    format!("{}.{}", quote(&a.database), quote(&a.table))
}
fn journal(d: &Definition) -> String {
    format!(
        "{}.{}",
        quote(&d.address.database),
        quote(&format!("{}_CHANGES", d.address.table))
    )
}
fn slots(d: &Definition, f: impl Fn(&str) -> String) -> String {
    d.slots
        .iter()
        .map(|s| f(&s.name))
        .collect::<Vec<_>>()
        .join(", ")
}
fn keys(d: &Definition, f: impl Fn(&str) -> String, join: &str) -> String {
    if d.key.is_empty() {
        "1".into()
    } else {
        d.key.iter().map(|s| f(s)).collect::<Vec<_>>().join(join)
    }
}
fn key_match(d: &Definition, left: &str, right: &str) -> String {
    keys(
        d,
        |k| {
            format!(
                "{left}.{} IS {right}.{}",
                quote(k),
                quote(&format!("key_{k}"))
            )
        },
        " AND ",
    )
}
