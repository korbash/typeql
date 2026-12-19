//! Private GitHub App for consumer projects. Read main directly even while
//! the release queue is idle or blocked in a long verification.
mod api;
mod first;
pub(in crate::server) use first::{bootstrap_build, open_pr};
pub use first::{first_release, init_pr};
mod export;
mod state;
#[cfg(test)]
mod tests;

use super::{Build, Config, ConsumerRepository, Phase, Proposal, Report, Result, Review};
use api::{Api, Remote, INVALID};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use state::Attempt;
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

static STOPPED: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    repository: String,
    repository_id: u64,
    app_id: u64,
    installation_id: u64,
    bot_id: u64,
    private_key: PathBuf,
    pub(super) project_tests: PathBuf,
    approvers: Vec<u64>,
    #[serde(default)]
    allow_self: bool,
}

impl Settings {
    pub(crate) fn validate(&self, config: &Config) -> Result<()> {
        let parts: Vec<_> = self.repository.split('/').collect();
        if config.pull_requests.is_some()
            || !self.project_tests.is_absolute()
            || !self.private_key.is_absolute()
            || parts.len() != 2
            || parts.iter().any(|part| {
                matches!(*part, "" | "." | "..")
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
            || [
                self.repository_id,
                self.app_id,
                self.installation_id,
                self.bot_id,
            ]
            .contains(&0)
            || self.approvers.is_empty()
            || self.approvers.contains(&0)
            || config
                .repository
                .file_name()
                .and_then(|v| v.to_str())
                .is_none_or(|v| v.starts_with('.'))
        {
            return Err("server: invalid GitHub App settings or conflicting pull_requests".into());
        }
        Ok(())
    }
}

fn oid(sha: &str) -> Result<&str> {
    if sha.len() == 40
        && sha
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        Ok(sha)
    } else {
        Err(INVALID.into())
    }
}
#[derive(Deserialize)]
struct GitObject {
    sha: String,
}
#[derive(Deserialize)]
struct Commit {
    sha: String,
    tree: GitObject,
    parents: Vec<GitObject>,
}
#[derive(Deserialize)]
struct Actor {
    id: u64,
    #[serde(rename = "type")]
    kind: Option<String>,
}
#[derive(Deserialize)]
struct Branch {
    sha: String,
    #[serde(rename = "ref")]
    name: String,
    repo: Option<Actor>,
}
#[derive(Deserialize)]
struct Pull {
    number: u64,
    base: Branch,
    head: Branch,
    user: Actor,
    state: String,
    draft: bool,
    merged: bool,
    merged_by: Option<Actor>,
    merge_commit_sha: Option<String>,
    mergeable: Option<bool>,
}
#[derive(Deserialize)]
struct Feedback {
    id: u64,
    user: Option<Actor>,
    body: Option<String>,
    state: Option<String>,
    commit_id: Option<String>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Admission {
    head: String,
    base: String,
    test: String,
    tree: String,
    request: u64,
}

pub(super) struct GitHub<'a, A = Api> {
    config: &'a Config,
    settings: &'a Settings,
    api: A,
}

impl<'a> GitHub<'a> {
    pub(super) fn new(config: &'a Config, settings: &'a Settings) -> Result<Self> {
        settings.validate(config)?;
        Ok(Self {
            config,
            settings,
            api: Api::connect(settings)?,
        })
    }
}

impl<A: Remote> GitHub<'_, A> {
    fn tip(&self) -> Result<String> {
        let r: Value = self.api.get("git/ref/heads/main")?;
        if r["ref"] != "refs/heads/main" || r["object"]["type"] != "commit" {
            return Err(INVALID.into());
        }
        Ok(oid(r["object"]["sha"].as_str().ok_or(INVALID)?)?.to_owned())
    }
    fn commit(&self, sha: &str) -> Result<Commit> {
        let c: Commit = self.api.get(&format!("git/commits/{}", oid(sha)?))?;
        oid(&c.tree.sha)?;
        if c.sha != sha {
            return Err(INVALID.into());
        }
        Ok(c)
    }
    fn pull(&self, n: u64) -> Result<Pull> {
        let pr: Pull = self.api.get(&format!("pulls/{n}"))?;
        if n == 0
            || pr.number != n
            || pr.base.repo.as_ref().map(|r| r.id) != Some(self.settings.repository_id)
        {
            return Err(INVALID.into());
        }
        Ok(pr)
    }
    // A GitHub approval must apply to the exact head. Later changes
    // requested or dismissals override the previous decision.
    fn admission_id(&self, p: &Pull) -> Result<Option<u64>> {
        let mut decisions = BTreeMap::new();
        let reviews: Vec<Feedback> = self.api.pages(&format!("pulls/{}/reviews", p.number))?;
        for review in reviews {
            let Some(actor) = review.user.as_ref() else {
                continue;
            };
            if !self.settings.approvers.contains(&actor.id) || actor.id == p.user.id {
                continue;
            }
            match review.state.as_deref() {
                Some("COMMENTED" | "PENDING") => continue,
                Some("APPROVED" | "DISMISSED" | "CHANGES_REQUESTED") => {
                    decisions.insert(actor.id, review);
                }
                _ => return Err(INVALID.into()),
            }
        }
        if decisions
            .values()
            .any(|r| r.state.as_deref() == Some("CHANGES_REQUESTED"))
        {
            return Ok(None);
        }
        let request = decisions
            .values()
            .filter(|r| {
                r.state.as_deref() == Some("APPROVED")
                    && r.commit_id.as_deref() == Some(&p.head.sha)
                    && r.body
                        .as_deref()
                        .is_some_and(|s| s.lines().any(|l| l.trim() == "/merge"))
            })
            .map(|r| r.id)
            .max();
        if request.is_some()
            || !self.settings.allow_self
            || !self.settings.approvers.contains(&p.user.id)
        {
            return Ok(request);
        }
        let comments: Vec<Feedback> = self.api.pages(&format!("issues/{}/comments", p.number))?;
        let command = format!("/merge {}", p.head.sha);
        for c in comments
            .iter()
            .rev()
            .filter(|c| c.user.as_ref().is_some_and(|u| u.id == p.user.id))
        {
            match c.body.as_deref().map(str::trim) {
                Some("/cancel") => return Ok(None),
                Some(s) if s == command => return Ok(Some(c.id)),
                _ => (),
            }
        }
        Ok(None)
    }
    fn admission(&self, p: &Pull) -> Result<Option<Admission>> {
        if p.state != "open"
            || p.draft
            || p.merged
            || p.base.name != "main"
            || p.head.repo.as_ref().map(|r| r.id) != Some(self.settings.repository_id)
        {
            return Ok(None);
        }
        let Some(request) = self.admission_id(p)? else {
            return Ok(None);
        };
        let base = oid(&p.base.sha)?;
        let head = oid(&p.head.sha)?;
        match p.mergeable {
            None => return Err("deploy adapter: GitHub is computing the merge".into()),
            Some(false) => return Ok(None),
            Some(true) => (),
        }
        let test = p.merge_commit_sha.as_deref().ok_or(INVALID)?;
        let c = self.commit(test)?;
        if !c.parents.iter().map(|o| o.sha.as_str()).eq([base, head]) {
            return Err("deploy adapter: test merge parents changed".into());
        }
        Ok(Some(Admission {
            head: head.into(),
            base: base.into(),
            test: test.into(),
            tree: c.tree.sha,
            request,
        }))
    }
    fn matches_merge(&self, attempt: &Attempt, sha: &str) -> Result<bool> {
        let p = &attempt.proposal;
        self.matches_pr(p.number, &p.base.commit, &p.head, &attempt.git_tree, sha)
    }

    fn matches_pr(
        &self,
        number: u64,
        base: &str,
        head: &str,
        tree: &str,
        sha: &str,
    ) -> Result<bool> {
        let actual = self.commit(sha)?;
        if actual.tree.sha != tree
            || !actual
                .parents
                .iter()
                .map(|p| p.sha.as_str())
                .eq([base, head])
        {
            return Ok(false);
        }
        let pr = self.pull(number)?;
        Ok(pr.merged
            && pr.state == "closed"
            && pr.base.name == "main"
            && pr.head.sha == head
            && pr.merge_commit_sha.as_deref() == Some(sha)
            && pr.merged_by.is_some_and(|actor| {
                actor.id == self.settings.bot_id && actor.kind.as_deref() == Some("Bot")
            }))
    }
    pub(super) fn main(&self) -> Result<Build> {
        self.control(|s| {
            self.observe(s)?;
            s.main().cloned()
        })
    }
    pub(super) fn approved(&self, n: u64) -> Result<Option<Proposal>> {
        let Some(a) = self.admission(&self.pull(n)?)? else {
            return Ok(None);
        };
        let base = self.main()?;
        if a.base != base.commit {
            return Err("deploy adapter: base changed".into());
        }
        let merge = self.export(&a.test, &a.tree)?;
        Ok(Some(Proposal {
            number: n,
            head: a.head,
            base,
            merge,
        }))
    }
    fn current(&self, p: &Proposal) -> Result<Option<Attempt>> {
        let Some(a) = self.admission(&self.pull(p.number)?)? else {
            return Ok(None);
        };
        if a.head != p.head || a.base != p.base.commit || a.test != p.merge.commit {
            return Ok(None);
        }
        Ok(Some(Attempt {
            proposal: p.clone(),
            git_tree: a.tree,
        }))
    }
    pub(super) fn review(&self, p: &Proposal) -> Result<Review> {
        self.control(|s| {
            self.observe(s)?;
            if let Some(last) = &s.last {
                if last.number == p.number
                    && last.head == p.head
                    && last.base == p.base
                    && s.main()? == &p.merge
                {
                    return Ok(Review::Merged);
                }
                if last == p {
                    return Ok(Review::MergedWithNewSha);
                }
            }
            if s.main()? == &p.base && self.current(p)?.is_some() {
                return Ok(Review::Current);
            }
            if s.pending.as_ref().is_some_and(|a| a.proposal == *p) {
                return Err("deploy adapter: merge outcome unresolved".into());
            }
            Ok(Review::Changed)
        })
    }
    pub(super) fn merge_if_current(&self, p: &Proposal) -> Result<()> {
        self.control(|s| {
            self.observe(s)?;
            if s.main()? != &p.base || s.pending.as_ref().is_some_and(|a| a.proposal != *p) {
                return Err("deploy: GitHub merge predecessor changed".into());
            }
            let attempt = self
                .current(p)?
                .ok_or("deploy: approval changed before merge")?;
            // Serialize attempts, including CLI retries. Persist the intent
            // before sending anything, even if the process dies in request().
            let first = s.pending.is_none();
            s.pending = Some(attempt);
            self.save(s)?;
            // GitHub conditions this call on the head only. Confirm base,
            // tree, actor and actual commit separately.
            let result = self.api.request(
                Method::PUT,
                &format!("pulls/{}/merge", p.number),
                Some(json!({"sha":p.head,"merge_method":"merge"})),
            );
            // A conflict on a retry cannot disprove a previous lost reply.
            if first && result.as_ref().is_err_and(|e| e == api::REFUSED) {
                s.pending = None;
                self.save(s)?;
            }
            self.observe(s)?;
            if s.main()? == &p.base {
                return Err(result
                    .err()
                    .unwrap_or_else(|| "deploy adapter: merge not yet confirmed".into()));
            }
            Ok(())
        })
    }
    pub(super) fn publish(&self, event: i64, report: &Report) -> Result<()> {
        let Some(p) = &report.proposal else {
            return Ok(());
        };
        self.control(|s| {
            if s.published >= event {
                return Ok(());
            }
            let status = match report.phase {
                Phase::Deployed => "success",
                Phase::Rejected => "failure",
                _ => "pending",
            };
            let description = format!(
                "TypeQL PR #{} · {:?} · event {event}",
                p.number, report.phase
            );
            let path = format!("statuses/{}", oid(&p.head)?);
            let status =
                json!({"context":"TypeQL / deployment","state":status,"description":description});
            self.api.request(Method::POST, &path, Some(status))?;
            s.published = event;
            Ok(())
        })
    }

    fn open_numbers(&self) -> Result<Vec<u64>> {
        #[derive(Deserialize)]
        struct Open {
            number: u64,
            draft: bool,
        }
        let pulls: Vec<Open> = self
            .api
            .pages("pulls?state=open&base=main&sort=created&direction=asc")?;
        Ok(pulls
            .into_iter()
            .filter(|p| !p.draft)
            .map(|p| p.number)
            .collect())
    }

    fn next_release(&self) -> Result<Value> {
        let base = self.main()?;
        for number in self.open_numbers()? {
            let Some(a) = self.admission(&self.pull(number)?)? else {
                continue;
            };
            if a.base != base.commit {
                return Err("deploy: model base moved".into());
            }
            if self.control(|s| Ok(s.admitted.get(&number) == Some(&a.request)))? {
                continue;
            }
            let lock = self.model_lock(&a.tree)?;
            return Ok(json!({"number": number, "head": a.head, "lock": lock}));
        }
        Ok(Value::Null)
    }

    fn discover(&self, mut enqueue: impl FnMut(u64) -> Result<()>) -> Result<()> {
        let mut scan = Ok(());
        for number in self.open_numbers()? {
            if let Err(error) = self.consider(number, &mut enqueue) {
                // A missing test merge or a bad project must not starve
                // the other open PRs.
                scan = Err(error);
            }
        }
        scan
    }

    fn consider(&self, number: u64, enqueue: &mut impl FnMut(u64) -> Result<()>) -> Result<()> {
        let Some(admission) = self.admission(&self.pull(number)?)? else {
            return Ok(());
        };
        let request = admission.request;
        if self.control(|s| Ok(s.admitted.get(&number) == Some(&request)))? {
            return Ok(());
        }
        enqueue(number)?;
        self.control(|s| {
            s.admitted.insert(number, request);
            Ok(())
        })
    }
}

fn client(config: &Config) -> Result<GitHub<'_>> {
    GitHub::new(
        config,
        config
            .github
            .as_ref()
            .ok_or("server: GitHub is not configured")?,
    )
}

/// A wake-up carries no authority: ask GitHub for the approved test merge.
pub fn next_release(config: &Config) -> Result<Value> {
    if !super::managed() {
        return Err("deploy: expected a managed installation".into());
    }
    let repo = client(config)?;
    let pending = match config.profile {
        typeql_protocol::refresh::SchemaProfile::Sqlite => {
            super::log::front(&super::Journal::open(config)?)?.is_some()
        }
        typeql_protocol::refresh::SchemaProfile::Snowflake => {
            crate::server::snowflake::Service::new(config)?.pending_release()?
        }
    };
    if pending {
        return Err("deploy: finish the pending Helm release before selecting another".into());
    }
    repo.next_release()
}

// Record the admission only in the stage Job. Merely looking up a lock or
// rejecting an unavailable image must never consume the approval.
pub(in crate::server) fn mark_staged(config: &Config, number: u64, head: &str) -> Result<()> {
    let repo = client(config)?;
    let a = repo
        .admission(&repo.pull(number)?)?
        .filter(|a| a.head == head)
        .ok_or("deploy: PR approval or head changed")?;
    repo.control(|s| {
        if a.base != s.main()?.commit {
            return Err("deploy: base changed before staging".into());
        }
        s.admitted.insert(number, a.request);
        Ok(())
    })
}

/// Operator-only commands. No HTTP endpoint can initialize or reset trust.
pub fn operator(config: &Config, command: &str, sha: &str) -> Result<()> {
    let repo = client(config)?;
    match command {
        "--github-init" => repo.initialize(sha),
        "--github-resume" => repo.resume(sha),
        _ => Err("server: unknown GitHub command".into()),
    }
}

pub async fn check(config: &Config) -> Result<()> {
    if config.github.is_none() {
        return Ok(());
    }
    let settings = config.clone();
    tokio::task::spawn_blocking(move || client(&settings)?.observe_current())
        .await
        .map_err(|_| "server: GitHub guard failed".to_string())?
}

// Supervised by the HTTP accept loop, independent of scheduler and PR tests.
pub(crate) async fn guard(config: Config) -> Result<()> {
    if config.github.is_none() {
        return std::future::pending().await;
    }
    loop {
        tokio::select! {
            _ = STOPPED.notified() => return Err(state::STOP.into()),
            _ = tokio::time::sleep(Duration::from_secs(15)) => (),
        }
        check(&config).await?;
    }
}

pub(crate) async fn discover(config: Config) {
    loop {
        let settings = config.clone();
        let result = tokio::task::spawn_blocking(move || {
            let repo = client(&settings)?;
            repo.discover(|n| {
                if settings.profile == typeql_protocol::refresh::SchemaProfile::Sqlite {
                    super::enqueue(&settings, n)?;
                } else {
                    crate::server::snowflake::Service::new(&settings)?
                        .deploy(&["--enqueue-pr", &n.to_string()])?;
                }
                Ok(())
            })
        })
        .await;
        if !matches!(result, Ok(Ok(()))) {
            eprintln!("typeql-server: GitHub admission scan incomplete")
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}
