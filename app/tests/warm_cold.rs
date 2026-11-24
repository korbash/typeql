//! A warm rebuild after each saved edit reports exactly what a cold build of
//! the same files reports (AGENTS.md: rebuilding replaces a module's
//! declarations atomically; an old result is never the current declaration).
use super::lsp_binary::lsp_test_binary;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

/// Saved files of one step; `None` deletes the file.
type Step<'a> = (&'a [(&'a str, Option<&'a str>)], &'a [&'a str]);

fn write(root: &Path, files: &[(&str, Option<&str>)]) {
    for (path, source) in files {
        let path = root.join(path);
        match source {
            Some(source) => {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, source).unwrap();
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn root(entry: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("typeql-warm-cold-{}", uuid::Uuid::new_v4()));
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk,"entrypoint":entry}).to_string(),
    )
    .unwrap();
    root
}

fn command(root: &Path, args: &[&str], store: Option<&str>) -> std::process::Output {
    let mut command = Command::new(lsp_test_binary());
    command
        .args(args)
        .current_dir(root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_STORE_FILE");
    if let Some(store) = store {
        command.env("TYPEQL_STORE_FILE", store);
    }
    command.output().unwrap()
}

/// `file:line message`, sorted: the whole diagnostic text of a build.
fn errors(output: std::process::Output) -> Vec<String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut errors = report["errors"]
        .as_array()
        .unwrap_or_else(|| panic!("{report}"))
        .iter()
        .map(|error| {
            let path = error["path"].as_str().unwrap();
            let file = Path::new(path).file_name().unwrap().to_string_lossy();
            let line = error["line"].as_u64().unwrap();
            (
                file.into_owned(),
                line,
                error["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    errors.sort();
    errors
        .into_iter()
        .map(|(file, line, message)| format!("{file}:{line} {message}"))
        .collect()
}

fn cold(entry: &str, files: &[(String, String)]) -> Vec<String> {
    let root = root(entry);
    for (path, source) in files {
        write(&root, &[(path, Some(source))]);
    }
    let report = errors(command(&root, &["rebuild"], Some(":memory:")));
    command(&root, &["owner", "stop"], Some(":memory:"));
    let _ = fs::remove_dir_all(root);
    report
}

/// Each step's warm rebuild over one store file, then a rebuild by a
/// restarted owner over the same store, equal the expected errors and a cold
/// build of the same files.
fn assert_steps(entry: &str, steps: &[Step]) {
    let warm = root(entry);
    let store = warm.join("warm.redb").to_string_lossy().into_owned();
    let mut current = std::collections::BTreeMap::new();
    for (index, (files, expected)) in steps.iter().enumerate() {
        write(&warm, files);
        for (path, source) in files.iter() {
            match source {
                Some(source) => current.insert(path.to_string(), source.to_string()),
                None => current.remove(*path),
            };
        }
        let expected = expected.iter().map(|e| e.to_string()).collect::<Vec<_>>();
        let files = current
            .iter()
            .map(|(path, source)| (path.clone(), source.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            cold(entry, &files),
            expected,
            "cold build of step {}",
            index + 1
        );
        assert_eq!(
            errors(command(&warm, &["rebuild"], Some(&store))),
            expected,
            "warm rebuild of step {}",
            index + 1
        );
    }
    let expected = steps.last().unwrap().1;
    command(&warm, &["owner", "stop"], Some(&store));
    assert_eq!(
        errors(command(&warm, &["rebuild"], Some(&store))),
        expected,
        "warm rebuild after an owner restart"
    );
    command(&warm, &["owner", "stop"], Some(&store));
    let _ = fs::remove_dir_all(warm);
}

const CORE_USER: &str = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ncore.User = tq.dimension()\nreturn core.User\n";
const CORE_USER_K: &str = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ncore.User = tq.dimension()\ncore.User:with_namespace(core).k = 1\nreturn core.User\n";
const B_K: &str = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ncore.User:with_namespace(core).k = 2\nreturn true\n";
const MAIN_AB: &str =
    "local tq = require('typeql')\nlocal User = require('a')\nrequire('b')\nreturn User\n";

#[test]
fn a_duplicate_key_publication_takes_the_key_once_the_holder_drops_it() {
    let dup: &[&str] = &["b.lua:3 duplicate export core.k"];
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(MAIN_AB)),
                    ("a.lua", Some(CORE_USER_K)),
                    ("b.lua", Some(B_K)),
                ],
                dup,
            ),
            (&[("a.lua", Some(CORE_USER))], &[]),
            (&[("a.lua", Some(CORE_USER_K))], dup),
            (&[("a.lua", Some(CORE_USER))], &[]),
        ],
    );
}

#[test]
fn a_duplicate_object_publication_takes_the_key_once_the_holder_drops_it() {
    let a = "local tq = require('typeql')\nlocal core = tq.namespace('core')\nreturn 1\n";
    let a_user = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ncore.User = tq.dimension()\nreturn 1\n";
    let b = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ncore.User = tq.dimension()\nreturn true\n";
    let main = "local tq = require('typeql')\nrequire('a')\nrequire('b')\nreturn tq.namespace('core').User\n";
    let dup: &[&str] = &["b.lua:3 duplicate export core.User"];
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("a.lua", Some(a_user)),
                    ("b.lua", Some(b)),
                ],
                dup,
            ),
            (&[("a.lua", Some(a))], &[]),
            (&[("a.lua", Some(a_user))], dup),
        ],
    );
}

#[test]
fn moving_a_metric_between_modules_reports_the_same_holder_as_a_cold_build() {
    let a = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ntq.set_default_namespace(core)\ncore.User = tq.dimension()\nlocal User = core.User\nUser:declare('age', tq.Number)\nUser.double = 5\nreturn User\n";
    let a_moved = a.replace("User.double = 5\n", "");
    let b = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ntq.set_default_namespace(core)\ntq.use(core)\nlocal User = core.User\nUser.triple = User.age * 3\nreturn true\n";
    let b_both = b.replace("return true", "User.double = 5\nreturn true");
    let main = "local tq = require('typeql')\nlocal User = require('a')\nrequire('b')\ntq.use('core')\nreturn User\n";
    let dup: &[&str] = &["b.lua:7 duplicate export core.double"];
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("a.lua", Some(a)),
                    ("b.lua", Some(b)),
                ],
                &[],
            ),
            (&[("b.lua", Some(&b_both))], dup),
            (&[("a.lua", Some(&a_moved))], &[]),
            (&[("a.lua", Some(a))], dup),
            (&[("b.lua", Some(b))], &[]),
        ],
    );
}

#[test]
fn equal_domains_from_a_changed_dimension_are_one_duplicate_check() {
    let core = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ntq.set_default_namespace(core)\ntq.use(core)\ncore.User = tq.dimension()\nlocal User = core.User\nUser:declare('email', tq.String)\nUser:declare('phone', tq.String|nil)\nreturn User\n";
    let core_total = core.replace("tq.String|nil", "tq.String");
    let m = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ntq.set_default_namespace(core)\ntq.use(core)\nlocal User = core.User\ncore.E = User.email:defined()\ncore.P = User.phone:defined()\ncore.E.m = 1\ncore.P.m = 2\nreturn true\n";
    let main =
        "local tq = require('typeql')\nlocal User = require('core')\nrequire('m')\nreturn User\n";
    let dup: &[&str] = &["m.lua:9 duplicate export core.m"];
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("core.lua", Some(core)),
                    ("m.lua", Some(m)),
                ],
                &[],
            ),
            (&[("core.lua", Some(&core_total))], dup),
            (&[("core.lua", Some(core))], &[]),
            (&[("core.lua", Some(&core_total))], dup),
        ],
    );
}

#[test]
fn modules_after_a_failed_require_retire_like_a_cold_build() {
    let core = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ntq.set_default_namespace(core)\ntq.use(core)\ncore.User = tq.dimension()\nlocal User = core.User\nUser:declare('age', tq.Number)\nUser.a = User.age + 1\n\nreturn User\n";
    let failing = core.replace("\nreturn User", "error('boom')\nreturn User");
    let rep = "local tq = require('typeql')\ntq.use('core')\nlocal r = tq.namespace('r')\ntq.set_default_namespace(r)\nlocal User = tq.namespace('core').User\nUser.ra = User.a * 2\nreturn true\n";
    let main = "local tq = require('typeql')\nlocal User = require('core')\nrequire('rep')\ntq.use('core')\ntq.use('r')\nreturn User\n";
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("core.lua", Some(core)),
                    ("rep.lua", Some(rep)),
                ],
                &[],
            ),
            (&[("core.lua", Some(&failing))], &["core.lua:9 boom"]),
            (&[("core.lua", Some(core))], &[]),
        ],
    );
}

#[test]
fn a_syntax_error_retires_the_modules_a_cold_build_never_reaches() {
    let core = "local tq = require('typeql')\nlocal core = tq.namespace('core')\ntq.set_default_namespace(core)\ntq.use(core)\ncore.User = tq.dimension()\nlocal User = core.User\nUser:declare('age', tq.Number)\nUser.twice = User.age * 2\nreturn User\n";
    let broken = core.replace("User.age * 2", "User.age * ");
    let rep = "local tq = require('typeql')\ntq.use('core')\nlocal r = tq.namespace('rep')\ntq.set_default_namespace(r)\nlocal User = tq.namespace('core').User\nUser.r = User.twice + 1\nreturn true\n";
    let main = "local tq = require('typeql')\nlocal User = require('core')\nrequire('rep')\ntq.use('rep'); tq.use('core')\nreturn User\n";
    let core_error = "core.lua:9 Invalid Lua syntax in module core";
    let main_error = "main.lua:2 Invalid Lua syntax in module core";
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("core.lua", Some(core)),
                    ("rep.lua", Some(rep)),
                ],
                &[],
            ),
            (&[("core.lua", Some(&broken))], &[core_error, main_error]),
            (&[("core.lua", Some(core))], &[]),
        ],
    );
}

#[test]
fn a_publication_on_a_failed_published_receiver_reports_only_the_cause() {
    let main = "local tq = require('typeql')\nlocal shop = tq.namespace('shop')\ntq.set_default_namespace(shop)\ntq.use(shop)\nshop.User = tq.dimension()\nlocal User = shop.User\nUser:declare('age', tq.Number)\nshop.Broken = User:filter(User.nope:gte(1))      -- 8 broken domain\nlocal Broken = shop.Broken\nBroken.m = 1                                     -- 10 publish on broken domain\nUser.r = User.m                                   -- 11 reader\nBroken.r2 = Broken.m + 1                          -- 12 reader on broken receiver\nUser.r3 = User.r + 1                              -- 13 transitive reader\nlocal L = User:filter(User.nope2:gte(1))          -- 14 local broken\nL.q = 1\nUser.r4 = User.q                                  -- 16\nreturn User\n";
    assert_steps(
        "main",
        &[(
            &[("main.lua", Some(main))],
            &[
                "main.lua:8 no metric nope",
                "main.lua:14 no metric nope2",
                "main.lua:16 no metric q",
            ],
        )],
    );
}

#[test]
fn an_ambiguous_lookup_published_on_one_line_is_reported_once() {
    let main = "local tq = require('typeql')\nlocal shop = tq.namespace('shop')\ntq.set_default_namespace(shop)\ntq.use(shop)\nshop.User = tq.dimension()\nshop.Purchase = tq.dimension()\nshop.User.m2 = 1\nshop.Purchase.m2 = 2\nshop.UP = shop.User | shop.Purchase\nshop.UP.d = shop.UP.m2\nreturn shop.User\n";
    assert_steps(
        "main",
        &[(
            &[("main.lua", Some(main))],
            &["main.lua:10 ambiguous metric m2"],
        )],
    );
}

#[test]
fn a_repeated_factory_publication_is_diagnosed_where_it_publishes() {
    let main = "local tq = require('typeql')\nlocal shop = tq.namespace('shop')\ntq.set_default_namespace(shop)\ntq.use(shop); tq.use('lib')\nshop.User = tq.dimension()\nlocal User = shop.User\nUser:declare('base_amount', tq.Number)\nlocal lib = require('lib')\nlib.publish(User, 'x2', 2)\nlib.publish(User, 'x2', 2)\n\nreturn User\n";
    let lib = "local tq = require('typeql')\nlocal lib = tq.namespace('lib')\ntq.set_default_namespace(lib)\ntq.use('shop')\nlocal M = {}\nfunction M.publish(D, name, k)\n  D[name] = D.base_amount * k      -- publishes with lib default (definition file)\n  return true\nend\nreturn M\n";
    assert_steps(
        "main",
        &[(
            &[("main.lua", Some(main)), ("lib.lua", Some(lib))],
            &["lib.lua:7 duplicate export lib.x2"],
        )],
    );
}

#[test]
fn an_ordinary_namespace_cannot_spell_a_file_namespace() {
    let main = "local tq = require('typeql')
local own = tq.file_namespace()
local named = tq.file_namespace('decoded')
local fake = tq.namespace('file:main')
return tq.Unit
";
    assert_steps(
        "main",
        &[(
            &[("main.lua", Some(main))],
            &["main.lua:4 namespace name file:main is reserved for tq.file_namespace"],
        )],
    );
}

#[test]
fn a_repaired_recovery_source_leaves_no_recovery_error() {
    let bad = "local tq = require('typeql')\nlocal probe = tq.namespace('wm.probe'); probe.P = tq.dimension(); tq.use(probe)\nlocal P = probe.P:with_namespace(probe)\nP:declare('id', tq.String, {inverse=true})\nP.broken = P.id:nope()\nlocal src = probe.P:materialized_as{database='fx', table='parties'}\nsrc.PID = src.id\nsrc.BROKEN = src.broken\ntq.namespace('wm.dwh').PARTIES = src\nprobe.P:from{tq.namespace('wm.dwh').PARTIES}\nreturn tq.Unit\n";
    let good = bad
        .replace("P.broken = P.id:nope()\n", "")
        .replace("src.BROKEN = src.broken\n", "");
    // The failed metric is the only cause: its column and `from` do not
    // cascade.
    let cause: &[&str] = &["project.lua:5 no method nope for receiver"];
    assert_steps(
        "project",
        &[
            (&[("project.lua", Some(good.as_str()))], &[]),
            (&[("project.lua", Some(bad))], cause),
            (&[("project.lua", Some(good.as_str()))], &[]),
        ],
    );
}

#[test]
fn a_one_of_decoder_over_a_failed_source_reports_causes_not_cascades() {
    // Party is assembled from two parts: a keyed table and an archive with
    // an explicit key; the source component of the identity comes from the
    // part filters (rule 7).
    let bad = "local tq = require('typeql')\nlocal probe = tq.namespace('c.probe'); tq.use(probe)\nprobe.Party = tq.dimension()\nlocal Party = probe.Party:with_namespace(probe)\nlocal PId = tq.product{src=tq.value(tq.String,'p')|tq.value(tq.String,'a'), nid=tq.String}\nParty:declare('id', PId, {inverse=true})\nParty:declare('label', tq.String | nil)\nParty.broken = Party.label:nope()\nlocal dwh = tq.namespace('c.dwh')\nlocal parties = probe.Party:filter(probe.Party.id.src:eq('p')):materialized_as{database='fx', table='parties', key={'PID'}}\nparties.PID = parties.id.nid; parties.PLABEL = parties.label\nparties.BROKEN = parties.broken\ndwh.PARTIES = parties\nlocal archive = probe.Party:filter(probe.Party.id.src:eq('a')):materialized_as{database='fx', table='archive', key={'AID'}}\narchive.AID = archive.id.nid; archive.ALABEL = archive.label\ndwh.ARCHIVE = archive\nprobe.Party:from{dwh.PARTIES, dwh.ARCHIVE}\nreturn tq.Unit\n";
    let good = bad
        .replace("Party.broken = Party.label:nope()\n", "")
        .replace("parties.BROKEN = parties.broken\n", "");
    assert_steps(
        "project",
        &[
            (&[("project.lua", Some(good.as_str()))], &[]),
            (
                &[("project.lua", Some(bad))],
                &["project.lua:8 no method nope for receiver"],
            ),
            (&[("project.lua", Some(good.as_str()))], &[]),
        ],
    );
}
