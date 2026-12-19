//! The pre-upgrade Job and the replacing pod share the normal deployment
//! queue. The verified intent holds admission closed across pod replacement.
use super::{
    adapter::Adapter, log, sqlite, Config, Journal, Phase, Proposal, PullRequests, Queue, Releases,
    Report, Result, Review,
};
use crate::workspace::Workspace;
use typeql_protocol::refresh::SchemaProfile;

pub fn managed() -> bool {
    std::env::var_os("TYPEQL_RELEASE_SDK").is_some()
}

fn oid(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(super) fn revision(config: &Config) -> Result<String> {
    let sdk = std::env::var("TYPEQL_RELEASE_SDK").unwrap_or_default();
    if (config.profile == SchemaProfile::Snowflake
        && !config
            .snowflake
            .iter()
            .flatten()
            .next()
            .is_some_and(|l| l.slot().is_some()))
        || !config.deployments()
        || !oid(&sdk)
        || Workspace::BUILD_REVISION != Some(sdk.as_str())
    {
        return Err("deploy: expected the pinned server image and PR adapter".into());
    }
    Ok(sdk)
}

pub(in crate::server) struct Target<'a> {
    pub number: u64,
    pub head: &'a str,
    pub sdk: &'a str,
}

impl Target<'_> {
    pub(super) fn matches(&self, p: &Proposal) -> bool {
        self.number == p.number && self.head == p.head && self.sdk == p.merge.sdk
    }

    pub(super) fn check(&self, report: &Report) -> Result<()> {
        if self.number != report.number
            || report.stage.as_ref().is_some_and(|s| !s.for_target(self))
            || report.proposal.as_ref().is_some_and(|p| !self.matches(p))
        {
            return Err("deploy: resume the existing PR with its original head and SDK".into());
        }
        Ok(())
    }
}

impl<R: PullRequests> Queue<'_, R> {
    fn opened(&self, driver: &impl Releases, report: &Report) -> Result<bool> {
        if report.phase != Phase::Verified {
            return Ok(false);
        }
        let intent = report.intent.as_ref().ok_or("deploy: missing intent")?;
        let p = report.proposal.as_ref().ok_or("deploy: missing proposal")?;
        let active = self.journal.transaction(|tx| driver.active(tx))?;
        if active.release != intent.release {
            return Ok(false);
        }
        if active.build != p.merge
            || active.slice_id != intent.slice_id
            || active.generation != intent.generation
            || active.data_run != intent.data_run
            || self.repository.review(p)? != Review::Merged
            || self.repository.main()? != p.merge
        {
            return Err("deploy: unconfirmed server handoff".into());
        }
        Ok(true)
    }

    pub(super) fn stage_target(&self, driver: &impl Releases, target: &Target<'_>) -> Result<()> {
        let front = log::front(self.journal)?;
        if self.config.github.is_some() {
            super::github::queue_stage(
                self.config,
                target,
                front.as_ref().map(|item| &item.report),
                |report| log::enqueue_report(self.journal, report),
            )?;
        } else if front.is_none() {
            self.enqueue(target.number)?;
        }
        // Re-read the durable ticket on every attempt, including after a
        // lost GitHub acknowledgement or a crash after the pointer commit.
        for _ in 0..12 {
            let item = log::front(self.journal)?.ok_or("deploy: lost queue head")?;
            target.check(&item.report)?;
            if self.opened(driver, &item.report)? {
                return Ok(());
            }
            let report = self
                .advance_for(driver, Some(target))?
                .ok_or("deploy: empty queue")?;
            if report.phase == Phase::Rejected || report.phase == Phase::Queued {
                return Err("deploy: rejected or changed proposal, see PR status".into());
            }
            if report.diagnostic.is_some() {
                return Err("deploy: unresolved outcome, retry the same PR and image".into());
            }
        }
        Err("deploy: confirmation still pending, retry the same PR and image".into())
    }

    pub(super) fn acknowledge(&self, driver: &impl Releases, head: &str, sdk: &str) -> Result<()> {
        let Some(mut item) = log::front(self.journal)? else {
            return Ok(());
        };
        if !self.opened(driver, &item.report)? {
            // A restart of the previous serving pod during preparation must
            // neither execute the queued PR nor release its pause.
            return Ok(());
        }
        let target = Target {
            number: item.report.number,
            head,
            sdk,
        };
        target.check(&item.report)?;
        let mut done = item.report.clone();
        done.phase = Phase::Deployed;
        done.diagnostic = None;
        item.record(self.journal, &done)
    }
}

pub fn stage(config: &Config, number: u64, head: &str) -> Result<()> {
    let sdk = revision(config)?;
    if number == 0 || !oid(head) {
        return Err("deploy: expected a PR number and full head SHA".into());
    }
    if config.profile == SchemaProfile::Snowflake {
        return crate::server::snowflake::Service::new(config)?.stage_target(&Target {
            number,
            head,
            sdk: &sdk,
        });
    }
    let journal = Journal::open(config)?;
    let repository = Adapter::new(config)?;
    let queue = Queue {
        config,
        journal: &journal,
        repository: &repository,
    };
    queue.stage_target(
        &sqlite::Driver::new(config, &journal, &repository),
        &Target {
            number,
            head,
            sdk: &sdk,
        },
    )
}

pub fn activate(config: &Config) -> Result<()> {
    let sdk = revision(config)?;
    let head = std::env::var("TYPEQL_RELEASE_HEAD").unwrap_or_default();
    if config.profile == SchemaProfile::Snowflake {
        return crate::server::snowflake::Service::new(config)?.activate_target(&head, &sdk);
    }
    let journal = Journal::open(config)?;
    let build = journal
        .active()?
        .filter(|build| build.sdk == sdk)
        .ok_or("deploy: active release requires a different SDK")?;
    // Check the actual installed executable, export and saved build before
    // this pod can resume increments. Job success alone cannot prove these.
    crate::release::model(config, &build)?;
    let repository = Adapter::new(config)?;
    let queue = Queue {
        config,
        journal: &journal,
        repository: &repository,
    };
    queue.acknowledge(
        &sqlite::Driver::new(config, &journal, &repository),
        &head,
        &sdk,
    )?;
    // Status publication cannot undo a verified switch or block a new
    // serving pod. Keep any missed event in the journal for the next pass.
    if log::deliver(&journal, &repository).is_err() {
        eprintln!("deploy: pending status retained in the outbox");
    }
    Ok(())
}
