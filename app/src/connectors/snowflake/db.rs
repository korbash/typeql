//! Consumer-owned configuration and read boundaries. SQL API requests can each
//! open a new session. No object here represents a transaction across requests.
use super::*;
use crate::web::{
    execution::{ExecutionLimits, ENVIRONMENT},
    settings::SnowflakeConfig,
    snowflake::Snowflake,
};
use std::env;

pub(super) type Rows = Vec<Vec<Option<String>>>;
type Transport = Box<dyn Fn(&str) -> Result<Rows>>;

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
    Ok(Box::new(move |sql| {
        runtime
            .block_on(client.refresh_statement(sql))
            .map_err(|_| "refresh: Snowflake SQL API statement failed".into())
    }))
}

/// For the opt-in SDK acceptance fixture. Never reachable from the adapter
/// request enum or Explorer. The harness prepares and inspects its own schema.
pub fn query(sql: &str) -> std::result::Result<Vec<Vec<Option<String>>>, String> {
    let run = || -> Result<Rows> { transport(config()?)?(sql) };
    run().map_err(|e| e.to_string())
}

pub(super) struct Db {
    pub(super) scope: AccessScope,
    pub(super) database: String,
    pub(super) schema: String,
    pub(super) coordinated: bool,
    pub(super) registry: Address,
    pub(super) max_batches: u64,
    pub(super) source_lag: Option<u64>,
    pub(super) serialized: bool,
    run: Transport,
}

impl Db {
    #[cfg(test)]
    pub(super) fn mock(scope: AccessScope, run: Transport) -> Self {
        Self {
            scope,
            database: "DB".into(),
            schema: "CONTROL".into(),
            coordinated: true,
            serialized: true,
            registry: Address {
                database: "raw".into(),
                table: "BATCHES".into(),
            },
            max_batches: 256,
            source_lag: None,
            run,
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

    pub(super) fn query(&self, sql: &str) -> Result<Rows> {
        (self.run)(sql)
    }

    fn context(&self) -> Result<()> {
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
            return Err("stale: Snowflake publication scope changed, replan".into());
        }
        Ok(())
    }
}
