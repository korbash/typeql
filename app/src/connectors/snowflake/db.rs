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
type Transport = Box<dyn Fn(&str, Option<&[String]>) -> Result<(Rows, Option<String>)>>;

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

fn transport(config: SnowflakeConfig) -> Result<(Transport, u64)> {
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
    Ok((
        Box::new(move |sql, counters| {
            runtime
                .block_on(client.refresh_with_id(sql, counters))
                .map_err(Into::into)
        }),
        limits.statement_timeout_seconds.value,
    ))
}

/// For the opt-in SDK acceptance fixture. Never reachable from the adapter
/// request enum or Explorer. The harness prepares and inspects its own schema.
pub fn query(sql: &str) -> std::result::Result<Vec<Vec<Option<String>>>, String> {
    let run = || -> Result<Rows> { transport(config()?)?.0(sql, None).map(|(rows, _)| rows) };
    run().map_err(|e| e.to_string())
}

pub(super) fn loader_mode() -> Result<bool> {
    let mode = optional("TYPEQL_SERVER_SNOWFLAKE")?;
    let loaders = optional("TYPEQL_SERVER_LOADERS")?;
    match (mode.as_deref(), loaders.as_deref()) {
        (Some("production"), Some("trusted")) => Ok(true),
        (Some("production"), _) | (_, Some("trusted")) => {
            Err("server: production Snowflake requires the trusted loader protocol".into())
        }
        _ => Ok(false),
    }
}

pub(super) struct Db {
    pub(super) inline: Option<super::inline::Routes>,
    load_owner: bool,
    pub(super) view_checks: Vec<Address>,
    /// The producer declares submitted deliveries immutable before admission.
    pub(super) trusted: bool,
    pub(super) scope: AccessScope,
    pub(super) database: String,
    pub(super) schema: String,
    // Chosen by trusted server state, never by the adapter wire request.
    // All other service tables stay in the connection's control schema.
    runs_schema: Option<String>,
    // The first server generation may use the control schema too. Its
    // delivery approval proofs are distinct from standalone discovery.
    pub(super) coordinated: bool,
    pub(super) registry: Address,
    pub(super) source_lag: Option<u64>,
    pub(super) serialized: bool,
    pub(super) timeout_seconds: u64,
    run: Transport,
}

const START_SECONDS: u64 = 10;
impl Db {
    #[cfg(test)]
    pub(super) fn mock(scope: AccessScope, run: Box<dyn Fn(&str) -> Result<Rows>>) -> Self {
        Self {
            inline: None,
            load_owner: false,
            view_checks: vec![],
            scope,
            trusted: false,
            database: "DB".into(),
            schema: "CONTROL".into(),
            runs_schema: None,
            coordinated: true,
            serialized: true,
            registry: Address {
                database: "raw".into(),
                table: "BATCHES".into(),
            },
            source_lag: None,
            timeout_seconds: 120,
            run: Box::new(move |sql, _| run(sql).map(|rows| (rows, None))),
        }
    }

    pub(super) fn open(expected: &AccessScope) -> Result<Self> {
        let db = Self::configured(expected)?;
        db.context()?;
        Ok(db)
    }

    fn configured(expected: &AccessScope) -> Result<Self> {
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
        let (run, timeout_seconds) = transport(config.clone())?;
        let db = Self {
            view_checks: vec![],
            scope,
            inline: None,
            load_owner: true,
            trusted: loader_mode()?,
            database: config.database.clone(),
            schema: config.schema.clone(),
            runs_schema: None,
            coordinated: optional("TYPEQL_REFRESH_DELIVERY")?.as_deref() == Some("coordinated"),
            serialized: optional("TYPEQL_REFRESH_WRITERS")?.as_deref() == Some("serialized"),
            registry,
            source_lag: optional("TYPEQL_REFRESH_SOURCE_LAG_SECONDS")?
                .map(|s| s.parse::<u64>())
                .transpose()
                .map_err(|_| "refresh: invalid source lag")?,
            run,
            timeout_seconds,
        };
        if !db.serialized {
            return Err("refresh: TYPEQL_REFRESH_WRITERS=serialized requires one sequential writer per source and target".into());
        }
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
        } else if self.trusted {
            return Err("server: missing named generation".into());
        }
        self.runs_schema = runs_schema.map(str::to_owned);
        if self.load_owner && self.trusted {
            let (models, id) = self.named_slot().ok_or("missing named slot")?;
            self.inline = Some(super::inline::Routes::load(
                id,
                models,
                &self.registry.database,
                &format!("{}.{}", self.database, self.schema),
            )?);
        }
        Ok(())
    }

    fn check_runs_schema(&self, schema: &str) -> Result<()> {
        if self.trusted {
            return self.check_slot(schema);
        }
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
        if let Some((_, id)) = self.named_slot() {
            return Ok(format!(
                "{}.{}.{}",
                quote(&self.database),
                quote(&self.schema),
                quote(&typeql_protocol::read_manifest::generation_table(
                    id, "_TQ_RUNS"
                )?)
            ));
        }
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

    pub(super) fn query_with_id(&self, sql: &str) -> Result<(Rows, Option<String>)> {
        (self.run)(&self.routed(sql)?, None)
    }

    pub(super) fn query(&self, sql: &str) -> Result<Rows> {
        self.query_with_id(sql).map(|(rows, _)| rows)
    }

    pub(super) fn summary(&self, sql: &str, counters: &[String]) -> Result<Rows> {
        (self.run)(&self.routed(sql)?, Some(counters)).map(|(rows, _)| rows)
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
        self.quoting()
    }

    fn quoting(&self) -> Result<()> {
        let param =
            self.query("SHOW PARAMETERS LIKE 'QUOTED_IDENTIFIERS_IGNORE_CASE' IN SESSION")?;
        if !matches!(param.as_slice(), [row] if row.first().and_then(Option::as_deref)==Some("QUOTED_IDENTIFIERS_IGNORE_CASE")
            && row.get(1).and_then(Option::as_deref).is_some_and(|v|v.eq_ignore_ascii_case("false")))
        {
            return Err("refresh: Snowflake requires QUOTED_IDENTIFIERS_IGNORE_CASE=FALSE".into());
        }
        Ok(())
    }

    /// A fixed control query can observe the context and the guarded data
    /// together. It must return a row even for an empty installation. The
    /// caller may use the handle for further work only after both checks.
    pub(super) fn observe(
        scope: &AccessScope,
        sql: impl FnOnce(&Db) -> Result<String>,
    ) -> Result<(Db, Rows)> {
        Self::configured(scope)?.read_control(sql)
    }

    pub(super) fn read_control(
        self,
        sql: impl FnOnce(&Db) -> Result<String>,
    ) -> Result<(Db, Rows)> {
        let sql = sql(&self)?;
        self.quoting()?;
        let rows = self.observed(&sql)?;
        Ok((self, rows))
    }

    pub(super) fn observed(&self, sql: &str) -> Result<Rows> {
        if !sql.trim_start().starts_with("SELECT ") {
            return Err("server: expected a read-only observation".into());
        }
        let mut rows = self.query(sql)?;
        if rows.is_empty() {
            return Err("server: missing Snowflake context".into());
        }
        for row in &mut rows {
            match row.as_slice() {
                [.., Some(db), Some(schema), Some(role)]
                    if db == &self.database
                        && schema == &self.schema
                        && role == &self.scope.role => {}
                _ => return Err("server: unexpected Snowflake context".into()),
            }
            row.truncate(row.len() - 3);
        }
        Ok(rows)
    }

    // A submission delayed in transit may start at most ten seconds
    // after our server-clock sample. Allow five seconds for cancellation.
    pub(super) fn limit_start(&self, p: &mut Program) -> Result<()> {
        let start = self
            .now_ms()?
            .checked_add(START_SECONDS * 1000)
            .ok_or("invalid start window")?;
        let limit = self
            .timeout_seconds
            .checked_mul(1000)
            .and_then(|ms| start.checked_add(ms))
            .ok_or("invalid publication deadline")?;
        p.window_ms = Some((start, limit));
        Ok(())
    }
    pub(super) fn uncertainty_seconds(&self) -> u64 {
        self.timeout_seconds + START_SECONDS + 5
    }

    pub(super) fn now_ms(&self) -> Result<u64> {
        let rows = self.query("SELECT DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP())")?;
        match rows.as_slice() {
            [row] => match row.as_slice() {
                [Some(ms)] => Ok(ms.parse()?),
                _ => Err("refresh: invalid Snowflake timestamp".into()),
            },
            _ => Err("refresh: missing Snowflake timestamp".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn control_observation_checks_quoting_and_every_rows_context_in_two_requests() {
        let query = "SELECT 7, CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()";
        for fault in [
            "", "quoting", "database", "schema", "role", "null", "missing",
        ] {
            let calls = Rc::new(Cell::new(0));
            let count = calls.clone();
            let scope = AccessScope {
                connection: "test".into(),
                role: "WRITER".into(),
                policy: "all".into(),
            };
            let db = Db::mock(
                scope,
                Box::new(move |sql| {
                    count.set(count.get() + 1);
                    if count.get() == 1 {
                        assert_eq!(
                            sql,
                            "SHOW PARAMETERS LIKE 'QUOTED_IDENTIFIERS_IGNORE_CASE' IN SESSION"
                        );
                        return Ok(vec![vec![
                            Some("QUOTED_IDENTIFIERS_IGNORE_CASE".into()),
                            Some((fault == "quoting").to_string()),
                        ]]);
                    }
                    assert_eq!(sql, query);
                    let expected = vec![
                        Some("7".into()),
                        Some("DB".into()),
                        Some("CONTROL".into()),
                        Some("WRITER".into()),
                    ];
                    let mut other = expected.clone();
                    match fault {
                        "database" => other[1] = Some("OTHER".into()),
                        "schema" => other[2] = Some("OTHER".into()),
                        "role" => other[3] = Some("OTHER".into()),
                        "null" => other[3] = None,
                        "missing" => return Ok(vec![]),
                        "" => return Ok(vec![expected]),
                        _ => panic!("a bad session must not read the journal"),
                    }
                    Ok(vec![expected, other])
                }),
            );
            let result = db.read_control(|_| Ok(query.into()));
            assert_eq!(calls.get(), if fault == "quoting" { 1 } else { 2 });
            if fault.is_empty() {
                assert_eq!(result.unwrap().1, [vec![Some("7".into())]]);
            } else {
                assert!(result.is_err(), "{fault}");
            }
        }
    }
}
