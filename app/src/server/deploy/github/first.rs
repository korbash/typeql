//! An empty production area may have no runnable main. Anchor the actual
//! base SHA, keep the attested PR export private, and write main.json only
//! after confirming the App's merge. No synthetic base Build is needed.
use super::{
    api::Remote,
    state::{self, State},
    *,
};
use crate::server::{
    deploy::{
        adapter::{Adapter, TestBase, TestProposal},
        helm,
    },
    snowflake::Service,
};
use typeql_protocol::refresh::SchemaProfile;

const CHANGED: &str = "deploy: first PR, approval, SDK or base changed";
const IO: &str = "deploy: first release needs a dedicated export volume";

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct First {
    number: u64,
    pub(super) admission: Admission,
    candidate: Build,
    project_run: String,
    intent: Option<Intent>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Intent {
    pub(super) release: String,
    pub(super) slice: String,
    pub(super) data_run: String,
}

impl First {
    fn matches(&self, n: u64, head: &str, sdk: &str) -> bool {
        self.number == n
            && self.admission.head == head
            && self.candidate.sdk == sdk
            && self.candidate.commit == self.admission.test
            && !self.project_run.trim().is_empty()
    }
}

impl<A: Remote> GitHub<'_, A> {
    pub(super) fn observe_current(&self) -> Result<()> {
        self.control(|s| self.observe(s))
    }

    fn empty(&self, base: &str) -> Result<()> {
        if self.config.repository.try_exists().map_err(|_| IO)?
            || self
                .config
                .repository
                .with_file_name(".github.json")
                .try_exists()
                .map_err(|_| IO)?
        {
            return Err("deploy: GitHub already initialized".into());
        }
        if self.tip()? != oid(base)? {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    pub(super) fn first_lock(&self, base: &str) -> Result<Value> {
        let _lock = self.lock()?;
        self.empty(base)?;
        for number in self.open_numbers()? {
            let Some(a) = self.admission(&self.pull(number)?)? else {
                continue;
            };
            if a.base != base {
                return Err(CHANGED.into());
            }
            let lock = self.model_lock(&a.tree)?;
            self.empty(base)?;
            return Ok(json!({"number":number,"head":a.head,"lock":lock}));
        }
        Ok(Value::Null)
    }

    pub(super) fn initialize_first(
        &self,
        base: &str,
        n: u64,
        head: &str,
        sdk: &str,
        prepare: impl FnOnce(&Admission) -> Result<(Build, String)>,
    ) -> Result<()> {
        let _lock = self.lock()?;
        if self
            .config
            .repository
            .with_file_name(".github.json")
            .try_exists()
            .map_err(|_| IO)?
        {
            let s = self.read()?;
            if s.stopped.is_some() {
                return Err(state::STOP.into());
            }
            let first = s.first.as_ref().ok_or(CHANGED)?;
            if s.trusted.is_none()
                && first.matches(n, head, sdk)
                && first.admission.base == base
                && self.tip()? == base
                && self.admission(&self.pull(n)?)?.as_ref() == Some(&first.admission)
            {
                return Ok(());
            }
            return Err(CHANGED.into());
        }
        self.empty(base)?;
        let a = self
            .admission(&self.pull(n)?)?
            .filter(|a| a.head == head && a.base == base)
            .ok_or(CHANGED)?;
        let (candidate, project_run) = prepare(&a)?;
        candidate.validate()?;
        self.empty(base)?;
        if candidate.sdk != sdk
            || candidate.commit != a.test
            || project_run.trim().is_empty()
            || self.admission(&self.pull(n)?)?.as_ref() != Some(&a)
        {
            return Err(CHANGED.into());
        }
        let request = a.request;
        self.save(&State {
            project: self.config.project.clone(),
            repository_id: self.settings.repository_id,
            app_id: self.settings.app_id,
            trusted: None,
            first: Some(First {
                number: n,
                admission: a,
                candidate,
                project_run,
                intent: None,
            }),
            pending: None,
            last: None,
            stopped: None,
            admitted: BTreeMap::from([(n, request)]),
            published: 0,
        })
    }

    pub(super) fn observe_first(&self, s: &mut State, tip: &str) -> Result<()> {
        let first = s.first.as_ref().ok_or(CHANGED)?;
        let a = &first.admission;
        let path = &self.config.repository;
        let exists = path.try_exists().map_err(|_| IO)?;
        if tip == a.base && !exists {
            if self.admission(&self.pull(first.number)?)?.as_ref() != Some(a) {
                return Err(CHANGED.into());
            }
            return Ok(());
        }
        if first.intent.is_some()
            && tip != a.base
            && self.matches_pr(first.number, &a.base, &a.head, &a.tree, tip)?
        {
            let mut actual = first.candidate.clone();
            actual.commit = tip.to_owned();
            if !exists || path.main()? == actual {
                state::atomic(path, &serde_json::to_vec(&actual).map_err(|_| IO)?)?;
                s.trusted = Some(actual);
                return Ok(());
            }
        }
        s.stopped = Some(tip.into());
        Err(state::STOP.into())
    }

    pub(super) fn first_candidate(&self, n: u64, head: &str, sdk: &str) -> Result<Build> {
        self.control(|s| {
            self.observe(s)?;
            let first = s
                .first
                .as_ref()
                .filter(|f| f.matches(n, head, sdk))
                .ok_or(CHANGED)?;
            Ok(first.candidate.clone())
        })
    }

    pub(super) fn confirm_first(
        &self,
        n: u64,
        head: &str,
        candidate: &Build,
        intent: Intent,
    ) -> Result<Build> {
        self.control(|s| {
            self.observe(s)?;
            let first = s
                .first
                .as_mut()
                .filter(|f| f.matches(n, head, &candidate.sdk) && f.candidate == *candidate)
                .ok_or(CHANGED)?;
            if s.trusted.is_some() {
                return s.main().cloned();
            }
            if first
                .intent
                .as_ref()
                .is_some_and(|i| i.release != intent.release)
            {
                return Err(CHANGED.into());
            }
            // Only a definitive rejection on the first attempt can discard
            // the intent. An uncertain reply may already have moved main.
            let initial = first.intent.is_none();
            first.intent = Some(intent);
            self.save(s)?;
            let result = self.api.request(
                Method::PUT,
                &format!("pulls/{n}/merge"),
                Some(json!({"sha":head,"merge_method":"merge"})),
            );
            if initial && result.as_ref().is_err_and(|e| e == api::REFUSED) {
                s.first.as_mut().ok_or(CHANGED)?.intent = None;
                self.save(s)?;
            }
            self.observe(s)?;
            s.trusted.clone().ok_or_else(|| {
                result
                    .err()
                    .unwrap_or_else(|| "deploy: first merge not confirmed".into())
            })
        })
    }
}

fn production(config: &Config) -> Result<()> {
    if config.profile != SchemaProfile::Snowflake
        || config
            .snowflake
            .iter()
            .flatten()
            .next()
            .and_then(|l| l.slot())
            .is_none()
    {
        return Err("deploy: first PR requires production Snowflake".into());
    }
    Ok(())
}

pub fn first_release(config: &Config, base: &str) -> Result<Value> {
    production(config)?;
    client(config)?.first_lock(base)
}

pub fn init_pr(config: &Config, base: &str, n: u64, head: &str) -> Result<()> {
    production(config)?;
    let sdk = helm::revision(config)?;
    let repo = client(config)?;
    repo.initialize_first(base, n, head, &sdk, |a| {
        let server = Service::new(config)?;
        let candidate = repo.export(&a.test, &a.tree)?;
        server.validate_bootstrap(&candidate)?;
        let run = Adapter::new(config)?.check_project(TestProposal {
            number: n,
            head: &a.head,
            base: TestBase::Initial { commit: &a.base },
            merge: &candidate,
        })?;
        Ok((candidate, run))
    })
}

/// The initial pin is the only consumer of an unmerged export.
pub(in crate::server) fn bootstrap_build(config: &Config) -> Result<Build> {
    if config.github.is_none() {
        return config.repository.main();
    }
    let repo = client(config)?;
    repo.control(|s| {
        repo.observe(s)?;
        if let Some(main) = &s.trusted {
            return Ok(main.clone());
        }
        production(config)?;
        let first = s.first.as_ref().ok_or(CHANGED)?;
        if first.candidate.sdk != helm::revision(config)? {
            return Err(CHANGED.into());
        }
        Ok(first.candidate.clone())
    })
}

pub(in crate::server) fn open_pr(
    config: &Config,
    server: &Service,
    n: u64,
    head: &str,
) -> Result<crate::release::Opened> {
    production(config)?;
    let repo = client(config)?;
    let candidate = repo.first_candidate(n, head, &helm::revision(config)?)?;
    server.open_checked(Some(&candidate), |opened| {
        repo.confirm_first(
            n,
            head,
            &candidate,
            Intent {
                release: opened.generation.clone(),
                slice: opened.slice_id.clone(),
                data_run: opened.run_id.clone(),
            },
        )
    })
}
