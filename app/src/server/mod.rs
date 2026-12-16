//! Server control plane. There is deliberately no HTTP entry point for
//! accepting a plan, running a check or opening a release.
pub mod adopt;
pub mod batches;
mod config;
mod database;
pub mod deploy;
mod http;
mod journal;
mod queue;
#[path = "../../examples/refresh_sqlite/mod.rs"]
pub mod refresh_sqlite;
pub mod scheduler;
pub mod snowflake;
mod writer;
pub(crate) use writer::check_generation;
pub use writer::{check_writer, register_generation};

pub use config::{generation, Build, Config, ConsumerRepository, Loader};
pub use database::{Database, Runner};
pub use http::{serve, BatchPublisher};
pub use journal::{pinned_generation, status, Journal};

pub type Result<T, E = String> = std::result::Result<T, E>;
pub(crate) static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Start only against trusted main metadata. A restart of an open release
/// never silently follows a new main or overwrites the active build.
pub fn start(config: &Config) -> Result<Journal> {
    let journal = Journal::open(config)?;
    if journal
        .read(|tx| Ok(Journal::current(tx)?.or(Journal::pinned(tx)?)))?
        .is_none()
    {
        journal.pin_main(&config.repository.main()?)?;
    }
    Ok(journal)
}

pub fn reconcile(config: &Config, journal: &Journal) -> Result<()> {
    let path = journal.path()?;
    let runner = Runner::new(config, Some(&path))?;
    journal.recover(&runner)?;
    journal.read(crate::release::active).map(drop)
}

pub fn check(config: &Config) -> Result<()> {
    http::credentials(config)?;
    let journal = start(config)?;
    reconcile(config, &journal)
}
