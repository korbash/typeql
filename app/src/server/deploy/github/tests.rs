use super::*;
use state::State;
use std::{
    cell::{Cell, RefCell},
    fs,
};

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}
fn build(c: char) -> Build {
    Build {
        commit: sha(c),
        tree: c.to_string().repeat(64),
        sdk: "sdk".into(),
        build_id: "build".into(),
    }
}
fn proposal() -> Proposal {
    Proposal {
        number: 17,
        head: sha('c'),
        base: build('a'),
        merge: build('b'),
    }
}
struct Fake {
    tip: Cell<char>,
    actor: Cell<u64>,
    tree: Cell<char>,
    parent: Cell<char>,
    rejection: Cell<Option<&'static str>>,
    reviews: RefCell<Value>,
    calls: RefCell<Vec<(String, Value)>>,
}
impl Fake {
    fn new() -> Self {
        Self {
            tip: Cell::new('a'),
            actor: Cell::new(8),
            tree: Cell::new('f'),
            parent: Cell::new('a'),
            rejection: Cell::new(None),
            reviews: RefCell::new(
                json!([{"id":11,"user":{"id":12},"body":"/merge","state":"APPROVED","commit_id":sha('c')}]),
            ),
            calls: RefCell::default(),
        }
    }
}
impl Remote for Fake {
    fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        if method != Method::GET {
            self.calls.borrow_mut().push((path.into(), body.unwrap()));
            if method == Method::PUT {
                assert_eq!(path, "pulls/17/merge");
                if let Some(reason) = self.rejection.get() {
                    return Err(reason.into());
                }
                self.tip.set('d');
                return Err("lost merge reply".into());
            }
            return Ok(json!({}));
        }
        let merged = self.tip.get() == 'd';
        match path.split('?').next().unwrap() {
            "git/ref/heads/main" => Ok(
                json!({"ref":"refs/heads/main","object":{"type":"commit","sha":sha(self.tip.get())}}),
            ),
            "pulls" => Ok(json!([{"number":17,"draft":false}])),
            "pulls/17" => Ok(json!({
                "number":17,"draft":false,"user":{"id":13},
                "head":{"sha":sha('c'),"ref":"topic","repo":{"id":5}},
                "base":{"sha":sha('a'),"ref":"main","repo":{"id":5}},
                "state":if merged {"closed"} else {"open"},"merged":merged,
                "merged_by":{"id":self.actor.get(),"type":"Bot"},"mergeable":true,
                "merge_commit_sha":if merged {sha('d')} else {sha('b')}
            })),
            "git/trees/ffffffffffffffffffffffffffffffffffffffff" => Ok(json!({
                "sha":sha('f'), "truncated":false, "tree":[{
                    "path":"typeql.lock","mode":"100644","type":"blob",
                    "sha":"ab4e6b651d60cf950363ce990c92b0fc1ef8a353"
                }]
            })),
            "git/blobs/ab4e6b651d60cf950363ce990c92b0fc1ef8a353" => Ok(json!({
                "sha":"ab4e6b651d60cf950363ce990c92b0fc1ef8a353",
                "encoding":"base64", "content":"eyJyZXZpc2lvbiI6InBpbiJ9"
            })),
            "pulls/17/reviews" => Ok(self.reviews.borrow().clone()),
            "issues/17/comments" => {
                Ok(json!([{"id":20,"user":{"id":13},"body":format!("/merge {}",sha('c'))}]))
            }
            p if p.starts_with("git/commits/") => {
                let id = p.trim_start_matches("git/commits/");
                let actual = id == sha('d');
                Ok(
                    json!({"sha":id,"tree":{"sha":sha(if actual{self.tree.get()}else{'f'})},
                "parents":[{"sha":sha(if actual{self.parent.get()}else{'a'})},{"sha":sha('c')}]}),
                )
            }
            _ => panic!("unexpected path {path}"),
        }
    }
}

fn fixture(test: impl FnOnce(&mut GitHub<'_, Fake>)) {
    let root = std::env::temp_dir().join(format!("tq-github-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let config:Config=serde_json::from_value(json!({
        "project":"test","profile":"sqlite","scope":{"connection":"sqlite","role":"writer","policy":"all"},
        "repository":root.join("main.json"),"journal":root.join("typeql-server.sqlite"),
        "adapter":root.join("adapter"),"listen":"127.0.0.1:0",
        "github":{"repository":"owner/repo","repository_id":5,"app_id":6,"installation_id":7,"bot_id":8,
            "private_key":root.join("key.pem"),"project_tests":root.join("tests"),"approvers":[12,13]}
    })).unwrap();
    config.validate().unwrap();
    let mut repo = GitHub {
        config: &config,
        settings: config.github.as_ref().unwrap(),
        api: Fake::new(),
    };
    fs::write(&config.repository, serde_json::to_vec(&build('a')).unwrap()).unwrap();
    repo.save(&State {
        project: "test".into(),
        app_id: 6,
        repository_id: 5,
        trusted: Some(build('a')),
        first: None,
        pending: None,
        last: None,
        stopped: None,
        admitted: BTreeMap::new(),
        published: 0,
    })
    .unwrap();
    test(&mut repo);
    fs::remove_dir_all(&root).unwrap();
}

fn empty_install(repo: &GitHub<'_, Fake>) {
    fs::remove_file(&repo.config.repository).unwrap();
    fs::remove_file(repo.config.repository.with_file_name(".github.json")).unwrap();
}

fn first_intent() -> first::Intent {
    first::Intent {
        release: "r".into(),
        slice: "cut".into(),
        data_run: "tested".into(),
    }
}

#[test]
fn first_pr_never_needs_an_executable_old_main_and_recovers_the_actual_sha() {
    fixture(|repo| {
        empty_install(repo);
        let base = sha('a');
        let head = sha('c');
        assert!(repo.first_lock(&sha('e')).is_err());
        assert_eq!(repo.first_lock(&base).unwrap()["lock"]["revision"], "pin");
        assert!(repo
            .initialize_first(&base, 17, &head, "sdk", |_| Err("tests failed".into()))
            .is_err());
        repo.initialize_first(&base, 17, &head, "sdk", |a| {
            assert_eq!(a.test, sha('b'));
            Ok((build('b'), "test-run".into()))
        })
        .unwrap();
        repo.initialize_first(&base, 17, &head, "sdk", |_| {
            panic!("repeated project tests")
        })
        .unwrap();
        assert!(!repo.config.repository.exists());
        assert!(repo.main().is_err());
        assert!(repo.first_candidate(17, &head, "wrong").is_err());
        assert!(repo.first_candidate(17, &sha('f'), "sdk").is_err());
        let candidate = repo.first_candidate(17, &head, "sdk").unwrap();
        assert_eq!(candidate, build('b'));
        assert!(repo.api.calls.borrow().is_empty());
        let actual = repo
            .confirm_first(17, &head, &candidate, first_intent())
            .unwrap();
        assert_eq!(actual.commit, sha('d'));
        assert_eq!(actual.tree, candidate.tree);
        assert_eq!(repo.main().unwrap(), actual);
        assert_eq!(repo.config.repository.main().unwrap(), actual);
        assert_eq!(
            repo.confirm_first(17, &head, &candidate, first_intent())
                .unwrap(),
            actual
        );
        assert_eq!(repo.api.calls.borrow().len(), 1);
    });
}

#[test]
fn first_pr_rejects_withdrawn_approval_external_merges_and_wrong_actor() {
    for reason in ["withdrawn", "unexpected", "actor", "tree", "parent"] {
        fixture(|repo| {
            empty_install(repo);
            let head = sha('c');
            repo.initialize_first(&sha('a'), 17, &head, "sdk", |_| {
                Ok((build('b'), "pass".into()))
            })
            .unwrap();
            match reason {
                "withdrawn" => {
                    repo.api.reviews.replace(json!([]));
                }
                "unexpected" => repo.api.tip.set('d'),
                "actor" => repo.api.actor.set(9),
                "tree" => repo.api.tree.set('e'),
                _ => repo.api.parent.set('f'),
            }
            assert!(repo
                .confirm_first(17, &head, &build('b'), first_intent())
                .is_err());
            assert!(!repo.config.repository.exists());
            if matches!(reason, "withdrawn" | "unexpected") {
                assert!(repo.api.calls.borrow().is_empty());
            }
        });
    }
}

#[test]
fn managed_selection_reads_the_approved_merge_lock_without_consuming_the_admission() {
    fixture(|repo| {
        let expected = json!({"number":17,"head":sha('c'),"lock":{"revision":"pin"}});
        assert_eq!(repo.next_release().unwrap(), expected);
        assert_eq!(repo.next_release().unwrap(), expected);
        repo.control(|s| {
            s.admitted.insert(17, 11);
            Ok(())
        })
        .unwrap();
        assert_eq!(repo.next_release().unwrap(), Value::Null);
        repo.api.reviews.replace(json!([]));
        assert_eq!(repo.next_release().unwrap(), Value::Null);
        assert!(repo.api.calls.borrow().is_empty());
    })
}

#[test]
fn direct_push_latches_stop_on_idle_and_restart_until_explicit_restoration() {
    fixture(|repo| {
        assert_eq!(repo.main().unwrap(), build('a'));
        repo.api.tip.set('e');
        assert!(repo.main().unwrap_err().contains(state::STOP));
        assert!(repo.resume(&sha('e')).is_err());
        assert!(repo.resume(&sha('a')).is_err());
        let again = GitHub {
            config: repo.config,
            settings: repo.settings,
            api: Fake::new(),
        };
        assert_eq!(again.main().unwrap_err(), state::STOP);
        assert!(again.review(&proposal()).is_err());
        again.resume(&sha('a')).unwrap();
        assert_eq!(again.main().unwrap(), build('a'));
        assert!(again.api.calls.borrow().is_empty());
    })
}

#[test]
fn manual_merge_without_intent_is_fatal_even_for_the_right_tree() {
    fixture(|repo| {
        repo.api.tip.set('d');
        assert!(repo.main().unwrap_err().contains(state::STOP));
    })
}

#[test]
fn real_sha_requires_app_actor_and_both_parents_and_tree() {
    for wrong in ["actor", "parent", "tree"] {
        fixture(|repo| {
            match wrong {
                "actor" => repo.api.actor.set(9),
                "parent" => repo.api.parent.set('e'),
                _ => repo.api.tree.set('e'),
            }
            assert!(repo
                .merge_if_current(&proposal())
                .unwrap_err()
                .contains(state::STOP));
            assert_eq!(repo.config.repository.main().unwrap(), build('a'));
        });
    }
}

#[test]
fn only_definitive_first_refusal_releases_the_merge_intent() {
    for lost_response in [false, true] {
        fixture(|repo| {
            let p = proposal();
            if lost_response {
                repo.api.rejection.set(Some("timeout"));
                assert!(repo.merge_if_current(&p).is_err());
            }
            repo.api.rejection.set(Some(api::REFUSED));
            assert_eq!(repo.merge_if_current(&p).unwrap_err(), api::REFUSED);
            *repo.api.reviews.borrow_mut() = json!([]);
            if lost_response {
                assert!(repo.review(&p).is_err());
                repo.api.tip.set('d');
                assert_eq!(repo.review(&p).unwrap(), Review::MergedWithNewSha);
            } else {
                assert_eq!(repo.review(&p).unwrap(), Review::Changed);
                repo.api.tip.set('d');
                assert!(repo.main().unwrap_err().contains(state::STOP));
            }
        });
    }
}

#[test]
fn lost_reply_reconciles_actual_sha_without_resubmitting_or_releasing_the_wrong_tree() {
    fixture(|repo| {
        let p = proposal();
        assert_eq!(repo.review(&p).unwrap(), Review::Current);
        repo.merge_if_current(&p).unwrap();
        assert_eq!(repo.review(&p).unwrap(), Review::MergedWithNewSha);
        let mut actual = p.clone();
        actual.merge.commit = sha('d');
        assert_eq!(repo.review(&actual).unwrap(), Review::Merged);
        assert_eq!(repo.main().unwrap(), actual.merge);
        assert_eq!(repo.config.repository.main().unwrap(), actual.merge);
        assert_eq!(
            repo.api.calls.borrow().as_slice(),
            [(
                "pulls/17/merge".into(),
                json!({"sha":p.head,"merge_method":"merge"})
            )]
        );
        let mut report = Report::queued(17);
        report.proposal = Some(actual);
        report.phase = Phase::Deployed;
        repo.publish(3, &report).unwrap();
        repo.publish(3, &report).unwrap();
        repo.publish(2, &report).unwrap();
        assert_eq!(repo.api.calls.borrow().len(), 2);
    })
}

#[test]
fn missing_test_merge_sha_never_admits_the_reviewed_head() {
    fixture(|repo| {
        let mut pr: Value = repo.api.get("pulls/17").unwrap();
        pr.as_object_mut().unwrap().remove("merge_commit_sha");
        let pull: Pull = serde_json::from_value(pr).unwrap();
        assert!(matches!(repo.admission(&pull), Err(e) if e == INVALID));
        assert!(repo.api.calls.borrow().is_empty());
        assert_eq!(repo.main().unwrap(), build('a'));
    })
}

#[test]
fn admission_is_explicit_bound_to_head_and_revocable() {
    fixture(|repo| {
        let mut count = 0;
        for _ in 0..2 {
            repo.discover(|n| {
                assert_eq!(n, 17);
                count += 1;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(count, 1);
        for (field, val) in [
            ("commit_id", json!(sha('e'))),
            ("body", json!("ok")),
            ("state", json!("DISMISSED")),
            ("user", json!({"id":4})),
        ] {
            let old = repo.api.reviews.borrow().clone();
            repo.api.reviews.borrow_mut()[0][field] = val;
            assert_eq!(repo.review(&proposal()).unwrap(), Review::Changed);
            assert!(repo.merge_if_current(&proposal()).is_err());
            *repo.api.reviews.borrow_mut() = old;
        }
        assert!(repo.api.calls.borrow().is_empty());
        *repo.api.reviews.borrow_mut() = json!([]);
        assert_eq!(repo.review(&proposal()).unwrap(), Review::Changed);
        let mut settings = repo.settings.clone();
        settings.allow_self = true;
        let solo = GitHub {
            config: repo.config,
            settings: &settings,
            api: Fake::new(),
        };
        *solo.api.reviews.borrow_mut() = json!([]);
        assert_eq!(solo.review(&proposal()).unwrap(), Review::Current);
    })
}
