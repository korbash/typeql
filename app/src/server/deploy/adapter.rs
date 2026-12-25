//! One message per process. Only the operator's configured executable can
//! be launched. The exporter and isolated test service live at the consumer.
use super::{
    Build, Config, ConsumerRepository, Journal, Phase, Proposal, PullRequests, Queue, Report,
    Result, Review,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const VERSION: u8 = 1;
const MAX_REQUEST: usize = 1024 * 1024;
const MAX_REPLY: u64 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const TEST_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const INVALID: &str = "deploy adapter: invalid or mismatched response";

#[derive(Serialize)]
struct Request<'a> {
    version: u8,
    project: &'a str,
    id: &'a str,
    request: Operation<'a>,
}

// The first base has an authenticated Git identity but no runnable SDK.
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum TestBase<'a> {
    Main(&'a Build),
    Initial { commit: &'a str },
}

#[derive(Serialize)]
pub(super) struct TestProposal<'a> {
    pub number: u64,
    pub base: TestBase<'a>,
    pub head: &'a str,
    pub merge: &'a Build,
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Operation<'a> {
    Main {},
    Approved {
        number: u64,
    },
    Review {
        proposal: &'a Proposal,
    },
    MergeIfCurrent {
        proposal: &'a Proposal,
    },
    ProjectTests {
        proposal: TestProposal<'a>,
    },
    Publish {
        event: i64,
        number: u64,
        phase: Phase,
        commit: Option<&'a str>,
        plan: Option<&'a super::Plan>,
        reason: Option<&'static str>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u8,
    project: String,
    id: String,
    response: Response,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Response {
    Main {
        build: Build,
    },
    Approved {
        proposal: Box<Proposal>,
    },
    NotApproved {},
    Review {
        state: Review,
    },
    MergeIfCurrent {
        commit: String,
    },
    ProjectTests {
        commit: String,
        passed: bool,
        run_id: String,
    },
    Publish {
        event: i64,
    },
}

// Do not forward raw exceptions, paths, data, or SQL to a PR.
fn reason(error: &str) -> &'static str {
    if error.starts_with("stale:") {
        "stale"
    } else if error.starts_with("deploy adapter:") {
        "adapter_unavailable"
    // These two name a history, which may itself contain a later word.
    } else if error.contains("accepted revisions another meaning") {
        "accepted_history_changed"
    } else if error.contains("supplier pause") {
        "supplier_pause_required"
    } else if error.contains("project tests") {
        "project_tests_failed"
    } else if error.contains("NoEvidence") {
        "no_evidence"
    } else if error.contains("Violation") {
        "violation"
    } else if error.contains("required data checks failed") {
        "data_checks_failed"
    } else if error.contains("base or reviewed head") {
        "review_changed"
    } else if error.contains("withdrawn") {
        "withdrawn"
    } else {
        "operator_review_required"
    }
}

pub(super) struct Adapter<'a> {
    program: std::path::PathBuf,
    config: &'a Config,
    github: Option<super::github::GitHub<'a>>,
}

impl<'a> Adapter<'a> {
    pub(super) fn new(config: &'a Config) -> Result<Self> {
        let program = config
            .github
            .as_ref()
            .map(|settings| settings.project_tests.as_path())
            .or(config.pull_requests.as_deref())
            .filter(|p| p.is_absolute())
            .ok_or("deploy: missing trusted pull_requests executable")?
            .canonicalize()
            .map_err(|_| "deploy adapter: executable unavailable")?;
        let exports = config
            .repository
            .parent()
            .ok_or("deploy adapter: missing export directory")?
            .canonicalize()
            .map_err(|_| "deploy adapter: export directory unavailable")?;
        // Never run an executable selected from an exported project, even
        // through a configured symlink. Export directories are tree digests.
        if program
            .strip_prefix(exports)
            .ok()
            .and_then(|p| p.iter().next())
            .and_then(|p| p.to_str())
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("deploy adapter: executable cannot come from an exported tree".into());
        }
        let github = config
            .github
            .as_ref()
            .map(|s| super::github::GitHub::new(config, s))
            .transpose()?;
        Ok(Self {
            program,
            config,
            github,
        })
    }
    pub(super) fn check_project(&self, proposal: TestProposal<'_>) -> Result<String> {
        let expected = &proposal.merge.commit;
        match self.call(Operation::ProjectTests { proposal })? {
            Response::ProjectTests {
                commit,
                passed,
                run_id,
            } if &commit == expected
                && !run_id.trim().is_empty()
                && run_id.len() <= 256
                && !run_id.chars().any(char::is_control) =>
            {
                if passed {
                    Ok(run_id)
                } else {
                    Err("deploy: project tests failed".into())
                }
            }
            _ => Err(INVALID.into()),
        }
    }

    fn call(&self, operation: Operation<'_>) -> Result<Response> {
        let timeout = if matches!(operation, Operation::ProjectTests { .. }) {
            TEST_TIMEOUT
        } else {
            TIMEOUT
        };
        let id = uuid::Uuid::new_v4().simple().to_string();
        let project = self.config.project.as_str();
        let mut bytes = serde_json::to_vec(&Request {
            version: VERSION,
            project,
            id: &id,
            request: operation,
        })
        .map_err(|_| "deploy adapter: cannot serialize request")?;
        bytes.push(b'\n');
        if bytes.len() > MAX_REQUEST {
            return Err("deploy adapter: oversized request".into());
        }
        // Both CLI and daemon may be called from a Tokio runtime. Keep pipe
        // deadlines independent of the calling executor, even in a DB fence.
        let program = self.program.to_owned();
        let response = std::thread::Builder::new()
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "deploy adapter: runtime unavailable")?
                    .block_on(exchange(&program, &bytes, timeout))
            })
            .map_err(|_| "deploy adapter: cannot start worker")?
            .join()
            .map_err(|_| "deploy adapter: interrupted worker")??;
        let reply: Reply = serde_json::from_slice(&response).map_err(|_| INVALID)?;
        if reply.version != VERSION || reply.id != id || reply.project != project {
            return Err(INVALID.into());
        }
        Ok(reply.response)
    }
}

async fn exchange(program: &Path, bytes: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    let mut command = tokio::process::Command::new(program);
    command
        .env_clear()
        .current_dir(program.parent().ok_or("deploy adapter: invalid path")?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|_| "deploy adapter: cannot start trusted executable")?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let operation = async {
        let write = async move {
            stdin
                .write_all(bytes)
                .await
                .map_err(|_| "deploy adapter: request interrupted")?;
            drop(stdin);
            Ok::<_, &str>(())
        };
        let read = async move {
            let mut reply = Vec::new();
            stdout
                .take(MAX_REPLY + 1)
                .read_to_end(&mut reply)
                .await
                .map_err(|_| "deploy adapter: read interrupted")?;
            if reply.len() as u64 > MAX_REPLY {
                return Err("deploy adapter: oversized response");
            }
            Ok(reply)
        };
        let (_, reply) = tokio::try_join!(write, read)?;
        if !child
            .wait()
            .await
            .map_err(|_| "deploy adapter: wait failed")?
            .success()
        {
            return Err("deploy adapter: unsuccessful exit");
        }
        Ok(reply)
    };
    let result = tokio::time::timeout(timeout, operation)
        .await
        .unwrap_or(Err("deploy adapter: timed out"));
    if result.is_err() {
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            // SAFETY: the live child owns a separate process group with its
            // PID. A descendant retaining either pipe must not hold the fence.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        let _ = child.kill().await;
    }
    result.map_err(str::to_owned)
}

impl ConsumerRepository for Adapter<'_> {
    fn main(&self) -> Result<Build> {
        if let Some(repo) = &self.github {
            return repo.main();
        }
        let Response::Main { build } = self.call(Operation::Main {})? else {
            return Err(INVALID.into());
        };
        build.validate()?;
        if self.config.repository.main()? != build {
            return Err("deploy adapter: main and exported attestation disagree".into());
        }
        Ok(build)
    }
}

impl PullRequests for Adapter<'_> {
    fn approved(&self, number: u64) -> Result<Option<Proposal>> {
        if let Some(repo) = &self.github {
            return repo.approved(number);
        }
        if number == 0 || i64::try_from(number).is_err() {
            return Err("deploy: invalid PR number".into());
        }
        match self.call(Operation::Approved { number })? {
            Response::NotApproved {} => Ok(None),
            Response::Approved { proposal }
                if proposal.number == number
                    && proposal.head.len() <= 256
                    && !proposal.head.chars().any(char::is_control) =>
            {
                Ok(Some(*proposal))
            }
            _ => Err(INVALID.into()),
        }
    }
    fn review(&self, proposal: &Proposal) -> Result<Review> {
        if let Some(repo) = &self.github {
            return repo.review(proposal);
        }
        match self.call(Operation::Review { proposal })? {
            Response::Review { state } => Ok(state),
            _ => Err(INVALID.into()),
        }
    }
    fn merge_if_current(&self, proposal: &Proposal) -> Result<()> {
        if let Some(repo) = &self.github {
            return repo.merge_if_current(proposal);
        }
        match self.call(Operation::MergeIfCurrent { proposal })? {
            Response::MergeIfCurrent { commit } if commit == proposal.merge.commit => Ok(()),
            _ => Err(INVALID.into()),
        }
    }
    fn project_tests(&self, proposal: &Proposal) -> Result<String> {
        self.check_project(TestProposal {
            number: proposal.number,
            head: &proposal.head,
            base: TestBase::Main(&proposal.base),
            merge: &proposal.merge,
        })
    }
    fn publish(&self, event: i64, report: &Report) -> Result<()> {
        if let Some(repo) = &self.github {
            return repo.publish(event, report);
        }
        let request = Operation::Publish {
            event,
            number: report.number,
            phase: report.phase,
            commit: report.proposal.as_ref().map(|p| p.merge.commit.as_str()),
            plan: report.plan.as_ref(),
            reason: report.diagnostic.as_deref().map(reason),
        };
        match self.call(request)? {
            Response::Publish { event: ack } if ack == event => Ok(()),
            _ => Err(INVALID.into()),
        }
    }
}

pub fn enqueue(config: &Config, number: u64) -> Result<i64> {
    let repo = Adapter::new(config)?;
    Queue {
        config,
        journal: &Journal::open(config)?,
        repository: &repo,
    }
    .enqueue(number)
}
pub fn report(config: &Config, ticket: i64) -> Result<Report> {
    super::log::report(&Journal::open(config)?, ticket)
}
pub fn once(config: &Config) -> Result<Option<Report>> {
    let repo = Adapter::new(config)?;
    Queue {
        config,
        journal: &Journal::open(config)?,
        repository: &repo,
    }
    .step()
}

pub async fn run(config: Config) {
    if !config.deployments() {
        return;
    }
    loop {
        let settings = config.clone();
        let result = tokio::task::spawn_blocking(move || once(&settings)).await;
        match result {
            Ok(Ok(Some(status))) if status.diagnostic.is_none() => continue,
            Ok(Ok(Some(status))) => eprintln!(
                "typeql-server: PR {} requires attention ({:?})",
                status.number, status.phase
            ),
            Ok(Ok(None)) => {}
            _ => eprintln!("typeql-server: consumer deployment queue unavailable"),
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    #[test]
    fn a_history_name_does_not_choose_the_reason() {
        let error = "deploy: moderation.Violation: accepted revisions another meaning";
        assert_eq!(reason(error), "accepted_history_changed");
        let error = "deploy: moderation.Violation: requires a supplier pause";
        assert_eq!(reason(error), "supplier_pause_required");
    }

    struct Local {
        directory: PathBuf,
        config: Config,
    }
    impl Local {
        fn new(script: &str) -> Self {
            let directory = std::env::temp_dir().join(format!("pr-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&directory).unwrap();
            let command = directory.join("adapter");
            fs::write(&command, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&command, fs::Permissions::from_mode(0o700)).unwrap();
            let config: Config = serde_json::from_value(json!({
                "project":"test", "profile":"sqlite",
                "scope":{"connection":"sqlite","role":"writer","policy":"all"},
                "read_scope":{"connection":"sqlite","role":"reader","policy":"all"},
                "repository":directory.join("main.json"),"journal":directory.join("typeql-server.sqlite"),
                "adapter":directory.join("refresh"),"listen":"127.0.0.1:0","pull_requests":command
            })).unwrap();
            Self { directory, config }
        }
    }

    impl Drop for Local {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    // Fixed local responses. Only the server-generated correlation identifier
    // and numeric event ID are reflected. No host command or remote access.
    const SCRIPT: &str = r#"
[ -z "$HOME$TYPEQL_REFRESH_RAW$TYPEQL_REFRESH_SQLITE$SNOWFLAKE_ROLE" ] || exit 5
IFS= read -r line || exit 6
id=${line#*\"id\":\"}
id=${id%%\"*}
base='{"commit":"c1","tree":"t1","sdk":"sdk","build_id":"b1"}'
case "$line" in
  *'"op":"approved","number":17'*)
    reply='{"op":"approved","proposal":{"number":17,"head":"pr1","base":'"$base"',"merge":{"commit":"c2","tree":"t2","sdk":"sdk","build_id":"b2"}}}'
    [ ! -f withdrawn ] || reply='{"op":"not_approved"}'
    ;;
  *'"op":"approved"'*) reply='{"op":"not_approved"}';;
  *'"op":"publish"'*)
    event=${line#*\"event\":}
    event=${event%%,*}
    printf '%s\n' "$line" >> status
    reply='{"op":"publish","event":'"$event"'}'
    ;;
  *'"op":"main"'*)
    [ ! -f merged ] || IFS= read -r base < main.json
    reply='{"op":"main","build":'"$base"'}'
    ;;
  *'"op":"review"'*)
    state=current
    [ ! -f merged ] || state=merged
    reply='{"op":"review","state":"'"$state"'"}'
    ;;
  *'"op":"merge_if_current"'*)
    reply='{"op":"merge_if_current","commit":"other"}'
    if [ -f permit ]; then
        [ ! -f merged ] || exit 8
        printf '%s\n' '{"commit":"c2","tree":"t2","sdk":"sdk","build_id":"b2"}' > main.json
        : > merged
        [ ! -f lose_reply ] || exit 9
        reply='{"op":"merge_if_current","commit":"c2"}'
    fi
    ;;
  *'"op":"project_tests"'*) reply='{"op":"project_tests","commit":"c2","passed":true,"run_id":"job1"}';;
  *) exit 7;;
esac
printf '{"id":"%s","project":"test","version":1,"response":%s}\n' "$id" "$reply"
"#;

    #[test]
    fn operator_can_only_enqueue_an_approved_pr_and_publish_its_status() {
        let local = Local::new(SCRIPT);
        let config = &local.config;
        Journal::initialize(config).unwrap();
        assert!(enqueue(config, 99).is_err());
        let ticket = enqueue(config, 17).unwrap();
        assert_eq!(report(config, ticket).unwrap().phase, Phase::Queued);
        fs::write(local.directory.join("withdrawn"), "").unwrap();
        assert_eq!(once(config).unwrap().unwrap().phase, Phase::Rejected);
        assert!(once(config).unwrap().is_none());
        let status = fs::read_to_string(local.directory.join("status")).unwrap();
        assert_eq!(status.lines().count(), 2);
        assert!(status.contains("\"reason\":\"withdrawn\""));
        assert!(!status.contains("diagnostic"));
    }

    #[test]
    fn refuses_a_program_from_the_project_export() {
        let mut local = Local::new(SCRIPT);
        let tree = local.directory.join("a".repeat(64));
        fs::create_dir(&tree).unwrap();
        let executable = tree.join("program");
        fs::rename(local.config.pull_requests.as_ref().unwrap(), &executable).unwrap();
        local.config.pull_requests = Some(executable);
        assert!(Adapter::new(&local.config).is_err());
    }

    #[tokio::test]
    async fn daemon_resumes_the_queue_and_delivers_pending_events_on_start() {
        let local = Local::new(SCRIPT);
        let config = &local.config;
        Journal::initialize(config).unwrap();
        let ticket = enqueue(config, 17).unwrap();
        fs::write(local.directory.join("withdrawn"), "").unwrap();
        let task = tokio::spawn(run(config.clone()));
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let events = fs::read_to_string(local.directory.join("status")).unwrap_or_default();
                if events.contains("\"reason\":\"withdrawn\"")
                    && report(config, ticket).unwrap().phase == Phase::Rejected
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        let _ = task.await;
    }

    #[test]
    fn require_exact_main_export_and_bound_test_and_merge_replies() {
        let local = Local::new(SCRIPT);
        let adapter = Adapter::new(&local.config).unwrap();
        let p = adapter.approved(17).unwrap().unwrap();
        assert_eq!(adapter.review(&p).unwrap(), Review::Current);
        assert_eq!(adapter.project_tests(&p).unwrap(), "job1");
        assert_eq!(
            adapter
                .check_project(TestProposal {
                    number: p.number,
                    base: TestBase::Initial {
                        commit: &p.base.commit
                    },
                    head: &p.head,
                    merge: &p.merge
                })
                .unwrap(),
            "job1"
        );
        assert!(adapter.merge_if_current(&p).is_err());
        fs::write(
            &local.config.repository,
            serde_json::to_string(&p.merge).unwrap(),
        )
        .unwrap();
        assert!(adapter.main().is_err());
        fs::write(
            &local.config.repository,
            serde_json::to_string(&p.base).unwrap(),
        )
        .unwrap();
        assert_eq!(adapter.main().unwrap(), p.base);
    }

    #[test]
    fn fresh_adapter_confirms_merged_commit_after_success_or_lost_reply() {
        for lost in [false, true] {
            let local = Local::new(SCRIPT);
            let config = &local.config;
            let adapter = Adapter::new(config).unwrap();
            let proposal = adapter.approved(17).unwrap().unwrap();
            fs::write(
                &config.repository,
                serde_json::to_string(&proposal.base).unwrap(),
            )
            .unwrap();
            assert_eq!(adapter.main().unwrap(), proposal.base);
            fs::write(local.directory.join("permit"), "").unwrap();
            if lost {
                fs::write(local.directory.join("lose_reply"), "").unwrap();
            }
            assert_eq!(adapter.merge_if_current(&proposal).is_err(), lost);
            let restarted = Adapter::new(config).unwrap();
            assert_eq!(restarted.review(&proposal).unwrap(), Review::Merged);
            assert_eq!(restarted.main().unwrap(), proposal.merge);
        }
    }

    #[test]
    fn rejects_uncorrelated_or_unknown_fields_without_echoing_adapter_output() {
        let local=Local::new("IFS= read -r line || exit 6
printf '%s' '{\"version\":1,\"project\":\"test\",\"id\":\"foreign\",\"response\":{\"op\":\"not_approved\"}}'");
        assert_eq!(
            Adapter::new(&local.config)
                .unwrap()
                .approved(17)
                .unwrap_err(),
            INVALID
        );
        let local =
            Local::new(&SCRIPT.replace("not_approved\"}", "not_approved\",\"extra\":\"private\"}"));
        assert_eq!(
            Adapter::new(&local.config)
                .unwrap()
                .approved(99)
                .unwrap_err(),
            INVALID
        );
    }

    #[tokio::test]
    async fn interrupts_stalled_or_oversized_exchanges() {
        for (script, timeout, expected) in [
            ("exec sleep 30", Duration::from_millis(150), "timed out"),
            (
                "IFS= read -r line; head -c 70000 /dev/zero",
                Duration::from_secs(5),
                "oversized",
            ),
        ] {
            let local = Local::new(script);
            let error = exchange(
                local.config.pull_requests.as_ref().unwrap(),
                b"{}\n",
                timeout,
            )
            .await
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }
}
