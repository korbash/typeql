use super::*;
use serde_json::json;
use typeql_protocol::refresh::{AccessScope, VERSION};

struct Installation {
    root: PathBuf,
    config: Config,
    journal: Journal,
}

impl Installation {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-release-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let config: Config = serde_json::from_value(json!({
            "project":"test",
            "read_scope":{"connection":"sqlite","role":"reader","policy":"all"},
            "profile":"sqlite",
            "scope":AccessScope{connection:"sqlite".into(),role:"writer".into(),policy:"all".into()},
            "repository":root.join("main.json"),
            "journal":root.join("typeql-server.sqlite"),
            "adapter":root.join("refresh_sqlite"),
            "listen":"127.0.0.1:0"
        })).unwrap();
        Journal::initialize(&config).unwrap();
        let journal = Journal::open(&config).unwrap();
        Self {
            root,
            config,
            journal,
        }
    }

    fn with_real_executors() -> Result<Self> {
        let mut i = Self::new();
        let executable = std::env::current_exe().map_err(error)?;
        let binaries = executable
            .parent()
            .and_then(Path::parent)
            .ok_or("missing test profile directory")?;
        let suffix = std::env::consts::EXE_SUFFIX;
        i.config.adapter = binaries.join(format!("typeql-refresh-sqlite{suffix}"));
        i.config.data_tests = Some(binaries.join(format!("typeql-data-tests-sqlite{suffix}")));
        Ok(i)
    }

    fn first(&self) -> Candidate {
        let build = Build {
            commit: "main1".into(),
            tree: "a".repeat(64),
            sdk: "b".repeat(40),
            build_id: "c".repeat(64),
        };
        fs::write(&self.config.repository, serde_json::to_vec(&build).unwrap()).unwrap();
        self.journal.pin_main(&build).unwrap();
        self.journal
            .transaction(|tx| {
                assert_eq!(active(tx)?, None);
                let release = pinned_generation(tx)?;
                let candidate = Candidate {
                    build,
                    generation: release.clone(),
                    database: generation(&self.config, &release)?,
                    release,
                    expected: None,
                    reused: false,
                };
                store::record(tx, &candidate)?;
                Ok(candidate)
            })
            .unwrap()
    }
}

fn evidence(config: &Config, candidate: &Candidate) -> Opened {
    let snapshot = ReleaseSnapshot {
        version: VERSION,
        request_id: "request".into(),
        scope: config.scope.clone(),
        pin: "pin".into(),
        heads: vec![],
        publications: vec![],
    };
    Opened {
        build: candidate.build.clone(),
        generation: candidate.generation.clone(),
        slice_id: fingerprint(&snapshot),
        snapshot,
        run_id: "checks".into(),
        manifest: ReadManifest {
            version: typeql_protocol::read_manifest::VERSION,
            profile: config.profile,
            scope: config
                .read_scope
                .clone()
                .unwrap_or_else(|| config.scope.clone()),
            sdk: typeql_core::ENGINE_HASH.into(),
            commit: candidate.build.commit.clone(),
            release: candidate.release.clone(),
            bindings: vec![],
        },
    }
}

pub(crate) fn open_fixture(tx: &Transaction, build: &Build, config: &Config) -> Result<()> {
    store::schema(tx)?;
    let release = pinned_generation(tx)?;
    let candidate = Candidate {
        build: build.clone(),
        generation: release.clone(),
        database: generation(config, &release)?,
        release,
        expected: None,
        reused: false,
    };
    store::record(tx, &candidate)?;
    let opened = evidence(config, &candidate);
    store::verification(tx, &candidate.release, 0, &opened)?;
    store::publish(tx, &candidate, &opened)
}

impl Drop for Installation {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn github_confirmation_changes_only_the_closed_candidates_commit() {
    let i = Installation::new();
    let first = i.first();
    let mut next = first.clone();
    next.expected = Some(first.release.clone());
    next.release = "second".to_string();
    next.build.commit = "testmerge".to_string();
    next.reused = true;
    let checked = evidence(&i.config, &next);
    let mut actual = next.build.clone();
    actual.commit = "merged".to_string();
    i.journal
        .transaction(|tx| {
            store::record(tx, &next)?;
            store::verification(tx, &next.release, 0, &checked)?;
            let mut wrong = actual.clone();
            wrong.tree = "other".into();
            assert!(confirm_merge(tx, &next.release, &next.build, &wrong).is_err());
            confirm_merge(tx, &next.release, &next.build, &actual)?;
            assert_eq!(store::load(tx, &next.release)?.unwrap().build, actual);
            let opened = store::verified(tx, &next.release)?;
            assert_eq!(opened.build, actual);
            assert_eq!(opened.manifest.commit, "merged");
            assert_eq!(opened.snapshot, checked.snapshot);
            assert_eq!(opened.run_id, checked.run_id);
            assert!(confirm_merge(tx, &next.release, &next.build, &actual).is_err());
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_complete_export_is_pinned_before_starting_the_owner() {
    let i = Installation::new();
    let source = i.root.join("export");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("typeql.lock"), "{}").unwrap();
    let digest = tree_digest(&source).unwrap();
    fs::create_dir(source.join(".typeql")).unwrap();
    fs::write(source.join(".typeql/model.redb"), "service data").unwrap();
    assert_eq!(tree_digest(&source).unwrap(), digest);
    fs::write(source.join("report.lua"), "return nil").unwrap();
    assert_ne!(tree_digest(&source).unwrap(), digest);
    let mut build = i.first().build;
    build.tree = tree_digest(&source).unwrap();
    let export = i.root.join(&build.tree);
    fs::rename(&source, &export).unwrap();
    assert_eq!(project::checked_tree(&i.config, &build).unwrap(), export);
    fs::write(export.join("typeql.lock"), "changed").unwrap();
    assert!(project::checked_tree(&i.config, &build).is_err());
    build.tree = "..".into();
    assert!(project::checked_tree(&i.config, &build).is_err());
}

#[test]
fn the_owner_uses_a_checked_private_copy_and_never_touches_the_export() {
    let i = Installation::new();
    let export = i.root.join("export");
    fs::create_dir_all(export.join("pages")).unwrap();
    fs::write(export.join("pages/report.lua"), "return nil").unwrap();
    let tree = tree_digest(&export).unwrap();
    let copy = project::working_copy(&i.config, &export, &tree).unwrap();
    assert_ne!(copy, export);
    fs::create_dir(copy.join(".typeql")).unwrap();
    fs::write(copy.join(".typeql/model.redb"), "model").unwrap();
    assert_eq!(
        copy,
        project::working_copy(&i.config, &export, &tree).unwrap()
    );
    assert!(!export.join(".typeql").exists());
    fs::write(copy.join("pages/report.lua"), "edited").unwrap();
    assert!(project::working_copy(&i.config, &export, &tree).is_err());
    assert_eq!(tree_digest(&export).unwrap(), tree);
}

#[test]
fn closed_candidate_survives_restart_and_a_failed_switch_is_invisible() {
    let i = Installation::new();
    let first = i.first();
    let opened = evidence(&i.config, &first);
    let repo = i.config.repository.as_path();
    assert_eq!(repo.main().unwrap(), first.build);
    let releases = Releases {
        config: &i.config,
        journal: &i.journal,
        repository: repo,
    };
    assert!(releases.open(&first.release).is_err());
    i.journal
        .transaction(|tx| store::verification(tx, &first.release, 0, &opened))
        .unwrap();
    let restarted = Journal::open(&i.config).unwrap();
    let releases = Releases {
        config: &i.config,
        journal: &restarted,
        repository: repo,
    };
    assert_eq!(releases.candidate(&first.release).unwrap(), first);
    assert_eq!(releases.verified(&first.release).unwrap(), opened);
    let switch = |fail: bool| {
        restarted.switch(None, &first.build, |tx| {
            first.check(tx)?;
            let _lock = first.reserve(&i.config, &i.journal)?;
            store::publish(tx, &first, &opened)?;
            if fail {
                return Err("interrupted".into());
            }
            Ok(())
        })
    };
    assert!(switch(true).is_err());
    assert_eq!(i.journal.transaction(active).unwrap(), None);
    switch(false).unwrap();
    assert!(switch(false).is_err());
    assert_eq!(i.journal.transaction(active).unwrap(), Some(opened.clone()));
    assert_eq!(
        releases
            .open_with(&first.release, |_, _| panic!("reapplied"))
            .unwrap(),
        opened
    );
    assert!(i
        .journal
        .transaction(|tx| store::begin_verification(tx, &first.release))
        .is_err());
    i.journal
        .transaction(|tx| {
            assert!(expect(tx, Some("another-release")).is_err());
            let readers: i64 = tx
                .query_row("SELECT COUNT(*) FROM tq_server_releases", [], |row| {
                    row.get(0)
                })
                .map_err(error)?;
            assert_eq!(readers, 1);
            Ok(())
        })
        .unwrap();
    let saved = i.root.join("unmounted");
    fs::rename(&first.database, &saved).unwrap();
    assert!(releases.open(&first.release).is_err());
    assert!(releases.open_first().is_err());
    assert!(!first.database.exists());
    fs::rename(saved, &first.database).unwrap();
    let db = Connection::open(&first.database).unwrap();
    db.execute("UPDATE _tq_server_generation SET installation='other'", [])
        .unwrap();
    assert!(releases.open_first().is_err());
}

#[test]
fn superseded_verification_cannot_override_a_later_refusal() {
    let i = Installation::new();
    let first = i.first();
    let earlier = i
        .journal
        .transaction(|tx| store::begin_verification(tx, &first.release))
        .unwrap();
    i.journal
        .transaction(|tx| store::begin_verification(tx, &first.release))
        .unwrap();
    assert!(i
        .journal
        .transaction(|tx| store::verification(
            tx,
            &first.release,
            earlier,
            &evidence(&i.config, &first)
        ))
        .is_err());
    assert!(i
        .journal
        .transaction(|tx| store::verified(tx, &first.release))
        .is_err());
}

#[test]
fn active_writer_and_reader_pin_the_same_generation_in_distinct_roles() {
    use crate::server::scheduler::ActiveRelease;
    let i = Installation::new();
    let build = Build {
        commit: "main1".into(),
        tree: "a".repeat(64),
        sdk: "b".repeat(40),
        build_id: "c".repeat(64),
    };
    i.journal.pin_main(&build).unwrap();
    i.journal
        .switch(None, &build, |tx| {
            super::open_fixture(tx, &build, &i.config)
        })
        .unwrap();
    i.journal
        .transaction(|tx| {
            let opened = active(tx)?.unwrap();
            assert_eq!(opened.snapshot.scope, i.config.scope);
            assert_eq!(Some(opened.manifest.scope), i.config.read_scope);
            assert_eq!(Active.current(tx)?, Some((build, opened.generation)));
            Ok(())
        })
        .unwrap();
    i.journal
        .transaction(|tx| {
            tx.execute("UPDATE tq_server_releases SET manifest='{}'", [])
                .map_err(error)?;
            Ok(())
        })
        .unwrap();
    assert!(i.journal.transaction(active).is_err());
}

#[test]
fn generation_is_pinned_for_readers_but_rejects_another_writer() {
    let i = Installation::new();
    let candidate = i.first();
    let db = Connection::open(&candidate.database).unwrap();
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    let lock = candidate.reserve(&i.config, &i.journal).unwrap();
    db.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |_| Ok(()))
        .unwrap();
    assert!(db.execute_batch("BEGIN IMMEDIATE").is_err());
    drop(lock);
    db.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    db.execute("UPDATE _tq_server_generation SET installation='other'", [])
        .unwrap();
    assert!(candidate.reserve(&i.config, &i.journal).is_err());
}

#[test]
fn copying_a_generation_keeps_committed_rows_and_separates_writers() {
    let i = Installation::new();
    let first = i.first();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let copy = Candidate {
        database: generation(&i.config, &id).unwrap(),
        release: id.clone(),
        generation: id.clone(),
        expected: Some(first.release.clone()),
        ..first.clone()
    };
    let source = Connection::open(&first.database).unwrap();
    source
        .execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE x(id INTEGER); INSERT INTO x VALUES (7)",
        )
        .unwrap();
    let target = store::copy_generation(&first.database, &copy.database).unwrap();
    i.journal
        .transaction(|tx| store::register_copy(&i.journal, tx, &target, &copy.generation))
        .unwrap();
    assert!(i
        .journal
        .transaction(|tx| store::register_copy(&i.journal, tx, &target, &copy.generation))
        .is_err());
    source.execute("UPDATE x SET id=8", []).unwrap();
    let dest = copy.reserve(&i.config, &i.journal).unwrap();
    let actual = dest
        .query_row("SELECT id,release FROM x,_tq_server_generation", [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .unwrap();
    assert_eq!(actual, (7, id));
}

#[path = "../../../examples/support/history.rs"]
mod producer;

/// The owner, SDK, server and both adapters must agree on their package.
/// Run with app/tests/support/release_fixture.sh from the repository root.
#[test]
#[ignore = "requires an isolated pinned SDK and the SQLite refresh and data-tests executors"]
fn first_open_with_the_real_owner_and_sqlite_executors() -> Result<()> {
    use crate::workspace::Workspace;
    let i = Installation::with_real_executors()?;
    let sdk =
        PathBuf::from(std::env::var_os("TYPEQL_RELEASE_TEST_SDK").ok_or("missing fixture SDK")?);
    let source = i.root.join("export");
    fs::create_dir(&source).map_err(error)?;
    let revision = Workspace::BUILD_REVISION.ok_or("fixture SDK revision is not embedded")?;
    fs::write(source.join("typeql.json"),json!({
        "library":sdk,"sdk":{"version":env!("CARGO_PKG_VERSION"),"revision":revision,"source":"fixture"}
    }).to_string()).map_err(error)?;
    let example = include_str!("../../../../docs/materialization-refresh.md")
        .split_once("```lua history\n")
        .unwrap()
        .1;
    let (users, rest) = example.split_once("local DealState =").unwrap();
    let table = rest
        .split_once("local U = history.User")
        .unwrap()
        .1
        .split_once("local H = history.Deal")
        .unwrap()
        .0;
    fs::write(
        source.join("model.lua"),
        format!("{users}local U = history.User{table}"),
    )
    .map_err(error)?;
    Workspace::load(&source)?.lock(false)?;
    let export = i.root.join(tree_digest(&source)?);
    fs::rename(&source, &export).map_err(error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&export, fs::Permissions::from_mode(0o555)).map_err(error)?;
    }
    let copy = project::working_copy(&i.config, &export, &tree_digest(&export)?)?;
    let project = Workspace::load(&copy)?;
    let result = (|| -> Result<()> {
        let raw =
            Connection::open(std::env::var_os("TYPEQL_REFRESH_RAW").ok_or("missing raw fixture")?)
                .map_err(error)?;
        producer::schema(&raw);
        raw.execute_batch("INSERT INTO USERS_V1 VALUES(1,91,1,'Ada')")
            .map_err(error)?;
        producer::manifest(&raw, "USERS", 1, false, &[0, 1]);
        let build = attest(&export, "main1", &i.config)?;
        fs::write(
            &i.config.repository,
            serde_json::to_vec(&build).map_err(error)?,
        )
        .map_err(error)?;
        let releases = Releases {
            config: &i.config,
            journal: &i.journal,
            repository: i.config.repository.as_path(),
        };
        let candidate = releases.prepare(&build, None)?;
        assert_eq!(candidate, releases.prepare(&build, None)?);
        assert!(releases.open(&candidate.release).is_err());
        let model = candidate.model(&i.config)?;
        scheduler::prepare_candidate(&i.config, &model, &build, &candidate.database)?;
        let checked = releases.verify(&candidate)?;
        assert_eq!(i.journal.transaction(active)?, None);
        let db = Connection::open(&candidate.database).map_err(error)?;
        db.execute("UPDATE USER_HISTORY SET NAME='changed'", [])
            .map_err(error)?;
        assert!(releases.open(&candidate.release).is_err());
        db.execute("UPDATE USER_HISTORY SET NAME='Ada'", [])
            .map_err(error)?;
        let mut advanced = build.clone();
        advanced.commit = "main2".into();
        fs::write(
            &i.config.repository,
            serde_json::to_vec(&advanced).map_err(error)?,
        )
        .map_err(error)?;
        assert!(releases.open(&candidate.release).is_err());
        assert_eq!(i.journal.transaction(active)?, None);
        fs::write(
            &i.config.repository,
            serde_json::to_vec(&build).map_err(error)?,
        )
        .map_err(error)?;
        let after_restart = Journal::open(&i.config)?;
        let releases = Releases {
            config: &i.config,
            journal: &after_restart,
            repository: i.config.repository.as_path(),
        };
        assert_eq!(releases.open(&candidate.release)?, checked);
        assert_eq!(releases.open_first()?, checked);
        let saved = i.journal.transaction(|tx| {
            tx.query_row(
                typeql_protocol::read_manifest::FETCH_SQLITE,
                rusqlite::params![
                    serde_json::to_string(&i.config.read_scope).unwrap(),
                    "sqlite"
                ],
                |r| r.get::<_, String>(1),
            )
            .map_err(error)
        })?;
        assert_eq!(
            serde_json::from_str::<ReadManifest>(&saved).map_err(error)?,
            checked.manifest
        );
        assert_eq!(
            checked.manifest.bindings[0].physical.database,
            format!("tq_release_{}", candidate.generation)
        );
        let private = releases.prepare(&advanced, Some(&candidate.release))?;
        assert_ne!(private.generation, candidate.generation);
        let copy = Connection::open(&private.database).map_err(error)?;
        copy.execute("UPDATE USER_HISTORY SET NAME='isolated'", [])
            .map_err(error)?;
        assert_eq!(
            db.query_row("SELECT NAME FROM USER_HISTORY", [], |row| row
                .get::<_, String>(0))
                .map_err(error)?,
            "Ada"
        );
        assert!(releases.verify(&private).is_err());
        let next = releases.prepare_reused(&advanced, &candidate.release)?;
        let next_checked = releases.verify(&next)?;
        assert_eq!(next.generation, candidate.generation);
        assert_ne!(next.release, candidate.release);
        db.execute("UPDATE _tq_server_generation SET release='different'", [])
            .map_err(error)?;
        assert!(releases
            .open_with(&next.release, |_, _| panic!(
                "merge called for another generation"
            ))
            .unwrap_err()
            .contains("generation identity"));
        db.execute(
            "UPDATE _tq_server_generation SET release=?",
            [&next.generation],
        )
        .map_err(error)?;
        let opened = releases.open_with(&next.release, |_, _| {
            fs::write(
                &i.config.repository,
                serde_json::to_vec(&advanced).map_err(error)?,
            )
            .map_err(error)
        })?;
        assert_eq!(opened, next_checked);
        assert!(releases.open(&candidate.release).is_err());
        Ok(())
    })();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&export, fs::Permissions::from_mode(0o755)).map_err(error)?;
    }
    crate::workspace_owner::stop(&project)?;
    assert!(!export.join(".typeql").exists());
    result
}

#[path = "tests/suite.rs"]
mod suite;
