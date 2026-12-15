use super::{Config, Result};
use crate::refresh_runner::{self, Adapter};
use std::path::{Path, PathBuf};
use typeql_protocol::refresh::{
    Discovery, RefreshPlan, RefreshReceipt, ReleaseRequest, ReleaseSnapshot, SchemaProfile,
};

/// Only a bound plan from the trusted owner may cross this interface.
/// Recovery returns the original plan as well as the publication evidence.
pub trait Database {
    fn path(&self) -> &Path;
    fn execute(&self, plan: &RefreshPlan) -> Result<RefreshReceipt>;
    fn dispatch(&self, plan: &RefreshPlan, ticket: &str) -> Result<RefreshReceipt>;
    fn recover(&self, plan: &RefreshPlan) -> Result<(RefreshPlan, RefreshReceipt)>;
}

pub struct Runner {
    config: Config,
    sqlite: PathBuf,
}

impl Runner {
    pub fn new(config: &Config, sqlite_path: Option<&Path>) -> Result<Self> {
        config.validate()?;
        if config.profile != SchemaProfile::Sqlite {
            return Err("server: Snowflake requires the shared writer journal".into());
        }
        let sqlite = sqlite_path.ok_or("server: select a SQLite generation")?;
        if !config.adapter.is_file()
            || !sqlite.is_absolute()
            || sqlite.parent() != config.journal.parent()
            || sqlite == config.journal
        {
            return Err("server: invalid adapter or generation path".into());
        }
        Ok(Self {
            config: config.clone(),
            sqlite: sqlite.to_owned(),
        })
    }

    fn adapter(&self) -> Adapter<'_> {
        Adapter {
            executable: &self.config.adapter,
            sqlite: Some(&self.sqlite),
            scope: Some(&self.config.scope),
            server: Some(&self.config),
            ticket: None,
        }
    }

    pub fn discover(&self, plan: &RefreshPlan) -> Result<Option<Discovery>> {
        refresh_runner::discover(self.adapter(), plan)
    }

    pub fn inspect_release(&self, request: &ReleaseRequest) -> Result<ReleaseSnapshot> {
        refresh_runner::inspect_release(self.adapter(), request)
    }
}

impl Database for Runner {
    fn path(&self) -> &Path {
        &self.sqlite
    }

    fn dispatch(&self, plan: &RefreshPlan, ticket: &str) -> Result<RefreshReceipt> {
        refresh_runner::execute(
            Adapter {
                ticket: Some(ticket),
                ..self.adapter()
            },
            plan,
        )
    }

    fn execute(&self, plan: &RefreshPlan) -> Result<RefreshReceipt> {
        refresh_runner::execute(self.adapter(), plan)
    }

    fn recover(&self, plan: &RefreshPlan) -> Result<(RefreshPlan, RefreshReceipt)> {
        refresh_runner::recover(self.adapter(), &plan.request, &plan.plan_id)
    }
}
