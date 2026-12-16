//! Consumer-owned configuration and read boundaries. SQL API requests can each
//! open a new session. No object here represents a transaction across requests.
use super::*;
use crate::web::{
    execution::{ExecutionLimits, ENVIRONMENT},
    settings::SnowflakeConfig,
    snowflake::Snowflake,
};
use std::env;

/// A verified change between two reads of the publication revision.
/// Only read-only callers can safely restart this observation.
#[derive(Debug)]
pub(super) struct RevisionChanged;

impl std::fmt::Display for RevisionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stale: Snowflake publication scope changed, replan")
    }
}

impl std::error::Error for RevisionChanged {}

pub(super) type Rows = Vec<Vec<Option<String>>>;
type Transport = Box<dyn Fn(&str, Option<&[String]>) -> Result<Rows>>;

fn variable(key: &str) -> Result<String> {
    env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("refresh: missing {key}").into())
}

fn optional(key: &str) -> Result<Option<String>> {
    match env::var(key) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => Err(format!("refresh: invalid {key}").into()),
    }
}

fn config() -> Result<SnowflakeConfig> {
    let account = variable("SNOWFLAKE_ACCOUNT")?;
    if !crate::web::matches(r"^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$", &account) {
        return Err("refresh: invalid SNOWFLAKE_ACCOUNT".into());
    }
    let database = variable("SNOWFLAKE_DATABASE")?;
    let schema = variable("SNOWFLAKE_SCHEMA")?;
    if database.contains('.') || schema.contains('.') {
        return Err("refresh: expected single database and schema names".into());
    }
    Ok(SnowflakeConfig {
        account,
        database,
        schema,
        user: variable("SNOWFLAKE_USER")?,
        role: variable("SNOWFLAKE_ROLE")?,
        warehouse: variable("SNOWFLAKE_WAREHOUSE")?,
        private_key: variable("SNOWFLAKE_PRIVATE_KEY")?,
        passphrase: optional("SNOWFLAKE_PRIVATE_KEY_PASSPHRASE")?.unwrap_or_default(),
    })
}

fn transport(config: SnowflakeConfig) -> Result<Transport> {
    // Reuse Explorer's key-pair authentication, request IDs, timeout, polling,
    // gzip and partition handling. No .env file, preview cap, or value decoder.
    let mut vars = std::collections::HashMap::new();
    for key in ENVIRONMENT
        .into_iter()
        .filter(|k| *k != "SNOWFLAKE_MAX_ROWS")
    {
        if let Some(value) = optional(key)? {
            vars.insert(key.to_owned(), (value, "environment"));
        }
    }
    let limits = ExecutionLimits::resolve(None, &vars)
        .map_err(|_| "refresh: invalid Snowflake execution limits")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = Snowflake::new(config, &limits)
        .map_err(|_| "refresh: cannot initialize Snowflake SQL API")?;
    Ok(Box::new(move |sql, counters| {
        runtime
            .block_on(client.refresh_statement(sql, counters))
            .map_err(|_| "refresh: Snowflake SQL API statement failed".into())
    }))
}

/// For the opt-in SDK acceptance fixture. Never reachable from the adapter
/// request enum or Explorer. The harness prepares and inspects its own schema.
pub fn query(sql: &str) -> std::result::Result<Vec<Vec<Option<String>>>, String> {
    let run = || -> Result<Rows> { transport(config()?)?(sql, None) };
    run().map_err(|e| e.to_string())
}

pub(super) struct Db {
    pub(super) scope: AccessScope,
    pub(super) database: String,
    pub(super) schema: String,
    // Chosen by trusted server state, never by the adapter wire request.
    // All other service tables stay in the connection's control schema.
    runs_schema: Option<String>,
    pub(super) coordinated: bool,
    pub(super) registry: Address,
    pub(super) max_batches: u64,
    pub(super) source_lag: Option<u64>,
    pub(super) serialized: bool,
    run: Transport,
}

impl Db {
    #[cfg(test)]
    pub(super) fn mock(scope: AccessScope, run: Box<dyn Fn(&str) -> Result<Rows>>) -> Self {
        Self {
            scope,
            database: "DB".into(),
            schema: "CONTROL".into(),
            runs_schema: None,
            coordinated: true,
            serialized: true,
            registry: Address {
                database: "raw".into(),
                table: "BATCHES".into(),
            },
            max_batches: 256,
            source_lag: None,
            run: Box::new(move |sql, _| run(sql)),
        }
    }

    pub(super) fn open(expected: &AccessScope) -> Result<Self> {
        let scope: AccessScope = serde_json::from_str(&variable("TYPEQL_REFRESH_SCOPE")?)
            .map_err(|_| "refresh: invalid TYPEQL_REFRESH_SCOPE")?;
        if expected != &scope || scope.role != variable("SNOWFLAKE_ROLE")? {
            return Err("refresh: Snowflake access scope mismatch".into());
        }
        let config = config()?;
        let batches = optional("TYPEQL_REFRESH_BATCHES")?.unwrap_or_else(|| "raw.BATCHES".into());
        let (database, table) = batches
            .rsplit_once('.')
            .ok_or("refresh: expected qualified BATCHES")?;
        let registry = Address {
            database: database.into(),
            table: table.into(),
        };
        let max_batches = optional("TYPEQL_REFRESH_MAX_BATCHES")?
            .as_deref()
            .unwrap_or("256")
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=256).contains(n))
            .ok_or("refresh: expected TYPEQL_REFRESH_MAX_BATCHES in 1..=256")?;
        let db = Self {
            scope,
            database: config.database.clone(),
            schema: config.schema.clone(),
            runs_schema: None,
            coordinated: optional("TYPEQL_REFRESH_DELIVERY")?.as_deref() == Some("coordinated"),
            serialized: optional("TYPEQL_REFRESH_WRITERS")?.as_deref() == Some("serialized"),
            registry,
            max_batches,
            source_lag: optional("TYPEQL_REFRESH_SOURCE_LAG_SECONDS")?
                .map(|s| s.parse::<u64>())
                .transpose()
                .map_err(|_| "refresh: invalid source lag")?,
            run: transport(config)?,
        };
        db.context()?;
        Ok(db)
    }

    pub(super) fn open_for_generation(
        scope: &AccessScope,
        runs_schema: Option<&str>,
    ) -> Result<Self> {
        Self::open(scope)?.with_runs_schema(runs_schema)
    }

    pub(super) fn with_runs_schema(mut self, runs_schema: Option<&str>) -> Result<Self> {
        self.set_runs_schema(runs_schema)?;
        Ok(self)
    }

    pub(super) fn runs_schema(&self) -> Option<&str> {
        self.runs_schema.as_deref()
    }

    pub(super) fn set_runs_schema(&mut self, runs_schema: Option<&str>) -> Result<()> {
        if let Some(schema) = runs_schema {
            self.check_runs_schema(schema)?;
        }
        self.runs_schema = runs_schema.map(str::to_owned);
        Ok(())
    }

    fn check_runs_schema(&self, schema: &str) -> Result<()> {
        if schema.is_empty()
            || schema.trim() != schema
            || schema.contains('.')
            || schema.chars().any(char::is_control)
            || schema.chars().count() > 255
            || schema == self.schema
        {
            return Err("refresh: expected a separate Snowflake archive schema".into());
        }
        Ok(())
    }

    /// Keep the default spelling for existing standalone installations.
    /// A generation can never select another database or another table.
    pub(super) fn runs_table(&self) -> Result<String> {
        let Some(schema) = &self.runs_schema else {
            return Ok("_TQ_RUNS".into());
        };
        self.check_runs_schema(schema)?;
        Ok(format!(
            "{}.{}.{}",
            quote(&self.database),
            quote(schema),
            quote("_TQ_RUNS")
        ))
    }

    /// Preserve released pins and sealed plans in the original control schema.
    pub(super) fn archive_pin(&self, pin: String) -> String {
        match &self.runs_schema {
            None => pin,
            Some(schema) => fingerprint(&("Snowflake run archive", &self.database, schema, pin)),
        }
    }

    pub(super) fn release_pin(&self, contents: &[String]) -> String {
        self.archive_pin(fingerprint(&(&self.database, &self.schema, contents)))
    }

    pub(super) fn query(&self, sql: &str) -> Result<Rows> {
        (self.run)(sql, None)
    }

    pub(super) fn summary(&self, sql: &str, counters: &[String]) -> Result<Rows> {
        (self.run)(sql, Some(counters))
    }

    pub(super) fn context(&self) -> Result<()> {
        let actual = self.query("SELECT CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()")?;
        if actual
            != [vec![
                Some(self.database.clone()),
                Some(self.schema.clone()),
                Some(self.scope.role.clone()),
            ]]
        {
            return Err("refresh: unexpected Snowflake session context".into());
        }
        let param =
            self.query("SHOW PARAMETERS LIKE 'QUOTED_IDENTIFIERS_IGNORE_CASE' IN SESSION")?;
        if !matches!(param.as_slice(), [row] if row.first().and_then(Option::as_deref)==Some("QUOTED_IDENTIFIERS_IGNORE_CASE")
            && row.get(1).and_then(Option::as_deref).is_some_and(|v|v.eq_ignore_ascii_case("false")))
        {
            return Err("refresh: Snowflake requires QUOTED_IDENTIFIERS_IGNORE_CASE=FALSE".into());
        }
        Ok(())
    }

    /// All supplier, ordinary, managed and approvals writers increment the
    /// same revision as their first DML in the transaction changing data.
    /// No DDL or role/policy changes are allowed while the scope is open.
    pub(super) fn revision(&self) -> Result<(u64, u64)> {
        if !self.serialized {
            return Err(
                "refresh: TYPEQL_REFRESH_WRITERS=serialized requires the shared revision protocol"
                    .into(),
            );
        }
        let rows = self.query(
            "SELECT REV, DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) FROM _TQ_LOCK LIMIT 2",
        )?;
        match rows.as_slice() {
            [row] => match row.as_slice() {
                [Some(rev), Some(ms)] => Ok((rev.parse()?, ms.parse()?)),
                _ => Err("refresh: invalid Snowflake lock record".into()),
            },
            _ => Err("refresh: _TQ_LOCK must have exactly one revision row".into()),
        }
    }

    pub(super) fn verify_revision(&self, rev: u64) -> Result<()> {
        if self.revision()?.0 != rev {
            return Err(RevisionChanged.into());
        }
        Ok(())
    }
}
