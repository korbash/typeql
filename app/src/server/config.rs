use super::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use typeql_protocol::refresh::{AccessScope, SchemaProfile};

/// Attestation from the consumer's protected main exporter, never a deployment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub commit: String,
    pub tree: String,
    pub sdk: String,
    pub build_id: String,
}

impl Build {
    pub fn validate(&self) -> Result<()> {
        for id in [&self.commit, &self.tree, &self.sdk, &self.build_id] {
            if id.is_empty()
                || id.len() > 256
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err("server: invalid main attestation identifiers".into());
            }
        }
        Ok(())
    }
}

pub trait ConsumerRepository {
    fn main(&self) -> Result<Build>;
}

impl ConsumerRepository for Path {
    fn main(&self) -> Result<Build> {
        let bytes = std::fs::read(self).map_err(|_| "server: cannot read main attestation")?;
        let build: Build =
            serde_json::from_slice(&bytes).map_err(|_| "server: invalid main attestation")?;
        build.validate()?;
        Ok(build)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Loader {
    pub token_env: String,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub project: String,
    pub profile: SchemaProfile,
    pub scope: AccessScope,
    #[serde(default)]
    pub read_scope: Option<AccessScope>,
    pub repository: PathBuf,
    pub journal: PathBuf,
    pub adapter: PathBuf,
    pub listen: SocketAddr,
    #[serde(default)]
    pub loaders: Vec<Loader>,
    #[serde(default)]
    pub data_tests: Option<PathBuf>,
    #[serde(default)]
    pub data_tests_every: Option<u64>,
    #[serde(default)]
    pub pull_requests: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<super::deploy::github::Settings>,
    /// Owner-provisioned schemas. The first entry belongs to bootstrap.
    #[serde(default)]
    pub snowflake: Option<Vec<super::deploy::snowflake::Layout>>,
    #[serde(default)]
    pub snowflake_owner: Option<PathBuf>,
    /// Provisioned independently of the synchronous Snowflake journal.
    #[serde(default)]
    pub snowflake_queue: bool,
}

fn valid(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && !s.chars().any(char::is_control)
}

impl Config {
    pub fn deployments(&self) -> bool {
        self.github.is_some() || self.pull_requests.is_some()
    }

    /// Service children receive only the environment of their executor.
    /// Always exclude names bound to HTTP credentials, even on collisions.
    pub fn configure_adapter(&self, command: &mut std::process::Command) {
        command.env_clear();
        // Server Snowflake calls run in-process. No child receives the
        // service role key or any of the supplier credentials.
        for &key in [
            "PATH",
            "HOME",
            "TMP",
            "TEMP",
            "TMPDIR",
            "SystemRoot",
            "WINDIR",
            "LANG",
            "LC_ALL",
            "TZ",
            "TYPEQL_REFRESH_RAW",
            "TYPEQL_REFRESH_BATCHES",
            "TYPEQL_REFRESH_PAUSED_AT",
            "TYPEQL_REFRESH_SCHEMA_APPROVALS",
            "TYPEQL_REFRESH_DELIVERY",
            "TYPEQL_REFRESH_FAIL",
        ]
        .iter()
        {
            if !self
                .loaders
                .iter()
                .any(|loader| loader.token_env.eq_ignore_ascii_case(key))
            {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|_| "server: cannot read config")?;
        let settings: Self = serde_json::from_slice(&bytes).map_err(|e| {
            format!(
                "server: invalid config at line {}, column {}",
                e.line(),
                e.column()
            )
        })?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(settings) = &self.github {
            settings.validate(self)?;
        }
        if [
            &self.project,
            &self.scope.connection,
            &self.scope.policy,
            &self.scope.role,
        ]
        .iter()
        .any(|id| !valid(id))
        {
            return Err("server: require project, connection, role and policy".into());
        }
        if let Some(reader) = &self.read_scope {
            if reader.role == self.scope.role
                || [&reader.connection, &reader.policy, &reader.role]
                    .iter()
                    .any(|id| !valid(id))
            {
                return Err(
                    "server: require a separate reader role and a complete reader scope".into(),
                );
            }
        }
        if !self.repository.is_absolute()
            || !self.adapter.is_absolute()
            || self.data_tests.as_ref().is_some_and(|p| !p.is_absolute())
            || self
                .pull_requests
                .as_ref()
                .is_some_and(|p| !p.is_absolute())
            || self.data_tests_every == Some(0)
            || self.profile == SchemaProfile::Sqlite
                && self.data_tests_every.is_some()
                && self.data_tests.is_none()
        {
            return Err("server: invalid repository, adapter or data test configuration".into());
        }
        let mut vars = BTreeSet::new();
        for loader in &self.loaders {
            let name = &loader.token_env;
            if name.is_empty()
                || !name.bytes().enumerate().all(|(i, b)| {
                    b == b'_' || b.is_ascii_uppercase() || (i > 0 && b.is_ascii_digit())
                })
                || !vars.insert(name)
                || loader.sources.is_empty()
                || loader.sources.iter().any(|s| {
                    !valid(s)
                        || !s.contains('.')
                        || s.split('.').any(|part| !valid(part) || part.contains('*'))
                })
                || loader.sources.iter().collect::<BTreeSet<_>>().len() != loader.sources.len()
            {
                return Err("server: invalid loader configuration".into());
            }
        }
        match self.profile {
            SchemaProfile::Sqlite => {
                if self.snowflake.is_some()
                    || self.snowflake_owner.is_some()
                    || self.snowflake_queue
                {
                    return Err(
                        "server: Snowflake configuration requires the Snowflake profile".into(),
                    );
                }
                if !self.journal.is_absolute()
                    || self.journal.file_name() != Some("typeql-server.sqlite".as_ref())
                {
                    return Err(
                        "server: use an absolute path ending in typeql-server.sqlite".into(),
                    );
                }
            }
            SchemaProfile::Snowflake => {
                let scope: Option<AccessScope> = std::env::var("TYPEQL_REFRESH_SCOPE")
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok());
                if std::env::var("TYPEQL_REFRESH_WRITERS").as_deref() != Ok("serialized")
                    || std::env::var("TYPEQL_REFRESH_DELIVERY").as_deref() != Ok("coordinated")
                    || std::env::var("TYPEQL_SERVER_LOADERS").as_deref()
                        != Ok(
                            if self
                                .snowflake
                                .as_ref()
                                .and_then(|v| v.first())
                                .is_some_and(|l| l.slot().is_some())
                            {
                                "trusted"
                            } else {
                                "guarded"
                            },
                        )
                    || std::env::var("SNOWFLAKE_ROLE").ok().as_ref() != Some(&self.scope.role)
                    || scope.as_ref() != Some(&self.scope)
                {
                    return Err(
                        "server: require serialized Snowflake writers and matching role and scope"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn generation(config: &Config, release: &str) -> Result<PathBuf> {
    if config.profile != SchemaProfile::Sqlite {
        return Err("server: invalid SQLite generation".into());
    }
    generation_path(&config.journal, release)
}

pub(super) fn generation_path(journal: &Path, release: &str) -> Result<PathBuf> {
    if release.len() != 32
        || !release
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err("server: invalid SQLite generation".into());
    }
    let dir = journal
        .parent()
        .ok_or("server: missing journal directory")?;
    Ok(dir.join(format!("tq_release_{release}.sqlite")))
}
