//! A warm rebuild after each saved edit gives exactly the model of a cold
//! build of the same files (AGENTS.md: rebuilding replaces a module's
//! declarations atomically; an old result is never the current declaration):
//! the same diagnostics, cells, names, `typeql sql` and `typeql schema`.
use super::lsp_binary::lsp_test_binary;
use crate::temp_project::TempProject;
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

fn root(entry: &str) -> TempProject {
    let root = TempProject::new("typeql-warm-cold");
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk,"entrypoint":entry}).to_string(),
    )
    .unwrap();
    root
}

fn command(root: &Path, args: &[&str], store: &str) -> std::process::Output {
    Command::new(lsp_test_binary())
        .args(args)
        .current_dir(root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .env("TYPEQL_STORE_FILE", store)
        .output()
        .unwrap()
}

/// The whole observable model of one build, with the project root spelled
/// `ROOT`: sorted `file:line message` diagnostics, the `cells` and `names`
/// of the build report, and the complete `typeql sql` and `typeql schema`
/// outputs (status, stdout and stderr).
#[derive(Debug, PartialEq)]
struct Snapshot {
    errors: Vec<String>,
    cells: String,
    names: String,
    sql: String,
    schema: String,
}

fn spelled(root: &Path, text: &str) -> String {
    let mut text = text.to_owned();
    let mut roots = vec![root.display().to_string()];
    if let Ok(canonical) = root.canonicalize() {
        roots.push(canonical.display().to_string());
    }
    roots.sort_by_key(|root| std::cmp::Reverse(root.len()));
    for root in roots {
        text = text.replace(&root, "ROOT");
    }
    sited(&text)
}

/// A diagnostic Name is keyed `<cell>:<hash of its site>` and a memoized
/// call by the hash of its function, and both hold the absolute path of the
/// project: they are spelled `SITE` and `CALL`.
fn sited(text: &str) -> String {
    let text = called(text);
    let text = text.as_str();
    let hex = |part: &[u8]| part.len() == 64 && part.iter().all(u8::is_ascii_hexdigit);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(':') {
        let (before, after) = (rest[..at].as_bytes(), rest[at..].as_bytes());
        out.push_str(&rest[..at]);
        if before.len() >= 64
            && hex(&before[before.len() - 64..])
            && after.len() > 64
            && hex(&after[1..65])
        {
            out.push_str(":SITE");
            rest = &rest[at + 65..];
        } else {
            out.push(':');
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    out
}

fn called(text: &str) -> String {
    const CALL: &str = "\"call\": \"";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(CALL) {
        let start = at + CALL.len();
        out.push_str(&rest[..start]);
        let hash = rest.as_bytes()[start..]
            .iter()
            .take_while(|b| b.is_ascii_hexdigit())
            .count();
        if hash == 64 {
            out.push_str("CALL");
            rest = &rest[start + 64..];
        } else {
            rest = &rest[start..];
        }
    }
    out.push_str(rest);
    out
}

fn snapshot(root: &Path, store: &str) -> Snapshot {
    let output = command(root, &["rebuild"], store);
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
    let pretty = |value: &Value| spelled(root, &serde_json::to_string_pretty(value).unwrap());
    let text = |args: &[&str]| {
        let output = command(root, args, store);
        spelled(
            root,
            &format!(
                "status {:?}\n--- stdout\n{}--- stderr\n{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    };
    Snapshot {
        errors: errors
            .into_iter()
            .map(|(file, line, message)| format!("{file}:{line} {message}"))
            .collect(),
        cells: pretty(&report["cells"]),
        names: pretty(&report["names"]),
        sql: text(&["sql"]),
        schema: text(&["schema"]),
    }
}

/// Lines of `warm` and `cold` that the other side lacks, for a readable
/// failure of a large comparison.
fn line_diff(warm: &str, cold: &str) -> String {
    let mut only = Vec::new();
    for (sign, from, other) in [("warm", warm, cold), ("cold", cold, warm)] {
        let mut remaining = other.lines().collect::<Vec<_>>();
        for line in from.lines() {
            match remaining.iter().position(|candidate| *candidate == line) {
                Some(index) => {
                    remaining.remove(index);
                }
                None => only.push(format!("{sign}: {line}")),
            }
        }
    }
    only.truncate(60);
    only.join("\n")
}

fn assert_same(warm: &Snapshot, cold: &Snapshot, what: &str) {
    assert_eq!(warm.errors, cold.errors, "{what}: errors");
    for (part, warm, cold) in [
        ("cells", &warm.cells, &cold.cells),
        ("names", &warm.names, &cold.names),
        ("sql", &warm.sql, &cold.sql),
        ("schema", &warm.schema, &cold.schema),
    ] {
        if warm != cold {
            let kept =
                std::env::temp_dir().join(format!("typeql-warm-cold-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&kept).unwrap();
            fs::write(kept.join("warm"), warm).unwrap();
            fs::write(kept.join("cold"), cold).unwrap();
            panic!(
                "{what}: {part} differ (both kept in {})\n{}",
                kept.display(),
                line_diff(warm, cold)
            );
        }
    }
}

fn cold(entry: &str, files: &[(String, String)]) -> Snapshot {
    let root = root(entry);
    for (path, source) in files {
        write(&root, &[(path, Some(source))]);
    }
    let store = root.join("cold.redb").to_string_lossy().into_owned();
    snapshot(&root, &store)
}

/// Each step's warm rebuild over one store file, then a rebuild by a
/// restarted owner over the same store, equal a cold build of the same
/// files, whose diagnostics are the expected ones.
fn assert_steps(entry: &str, steps: &[Step]) {
    let warm = root(entry);
    let store = warm.join("warm.redb").to_string_lossy().into_owned();
    let mut current = std::collections::BTreeMap::new();
    let mut last = None;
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
        let cold = cold(entry, &files);
        assert_eq!(cold.errors, expected, "cold build of step {}", index + 1);
        let built = snapshot(&warm, &store);
        assert_same(
            &built,
            &cold,
            &format!("warm rebuild of step {}", index + 1),
        );
        last = Some(cold);
    }
    command(&warm, &["owner", "stop"], &store);
    assert_same(
        &snapshot(&warm, &store),
        &last.unwrap(),
        "warm rebuild after an owner restart",
    );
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
    // When the change makes the two domains equal, the second publication of
    // the module waits at its parked address in both builds and follows its
    // own domain, so it returns when the domains differ again.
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

const DEALS_SCHEMA: &str = "local tq = require('typeql')
local deals = tq.namespace('deals')
tq.use(deals)
deals.User = tq.dimension()
deals.Deal = tq.dimension()
local user = deals.User:with_namespace(deals)
user:declare('id', tq.Integer, {inverse=true})
user:declare('country', tq.String | nil)
local deal = deals.Deal:with_namespace(deals)
deal:declare('id', tq.Integer, {inverse=true})
deal:declare('amount', tq.Number)
return true
";
const DEALS_TABLES: &str = "local tq = require('typeql')
local deals = tq.use('deals')
local dwh = tq.namespace('dwh')
local u = deals.User:materialized_as{database='dwh', table='USERS'}
u.USER_ID = u.id
u.COUNTRY = u.country
dwh.USERS = u
local t = deals.Deal:materialized_as{database='dwh', table='DEALS'}
t.DEAL_ID = t.id
t.AMOUNT = t.amount
t.RAW_FLAG = tq.unused
dwh.DEALS = t
deals.Deal:from{dwh.DEALS}
deals.User:from{dwh.USERS}
return true
";
const DEALS_METRICS: &str = "local tq = require('typeql')
local deals = tq.use('deals')
local fin = tq.namespace('fin')
tq.set_default_namespace(fin)
local Deal, User = deals.Deal, deals.User
Deal.double = Deal.amount * 2
User.code = User.id + 1
return true
";
const DEALS_PROJECT: &str = "local tq = require('typeql')
require('schema')
require('tables')
require('metrics')
local deals = tq.use('deals')
tq.use('fin')
return deals.Deal
";

fn deals() -> [(&'static str, Option<&'static str>); 4] {
    [
        ("project.lua", Some(DEALS_PROJECT)),
        ("schema.lua", Some(DEALS_SCHEMA)),
        ("tables.lua", Some(DEALS_TABLES)),
        ("metrics.lua", Some(DEALS_METRICS)),
    ]
}

/// Review 8, 3.1: the tables and their `from` move to a module that executes
/// before the old holder re-executes, and back.
#[test]
fn moving_table_publications_between_modules_matches_a_cold_build() {
    let body = DEALS_TABLES
        .trim_start_matches("local tq = require('typeql')\n")
        .trim_end_matches("return true\n");
    let metrics = DEALS_METRICS.replace("return true\n", body) + "return true\n";
    let empty = "local tq = require('typeql')\nreturn true\n";
    assert_steps(
        "project",
        &[
            (&deals(), &[]),
            (
                &[("tables.lua", Some(empty)), ("metrics.lua", Some(&metrics))],
                &[],
            ),
            (
                &[
                    ("tables.lua", Some(DEALS_TABLES)),
                    ("metrics.lua", Some(DEALS_METRICS)),
                ],
                &[],
            ),
        ],
    );
}

/// Review 8, 3.3: a namespace entry is declared by `tq.namespace`, not by a
/// `tq.use` of the module that happened to execute again; it stays while a
/// module declares it.
#[test]
fn namespace_entries_follow_their_declarations_not_the_executed_modules() {
    let extra = "local tq = require('typeql')
local deals = tq.use('deals')
tq.set_default_namespace(tq.namespace('fin'))
deals.Deal.triple = deals.Deal.amount * 3
return true
";
    let with_extra = DEALS_PROJECT.replace(
        "require('metrics')\n",
        "require('metrics')\nrequire('extra')\n",
    );
    let without_use = with_extra.replace("tq.use('fin')\n", "");
    assert_steps(
        "project",
        &[
            (&deals(), &[]),
            (
                &[
                    ("project.lua", Some(&with_extra)),
                    ("extra.lua", Some(extra)),
                ],
                &[],
            ),
            (&[("project.lua", Some(&without_use))], &[]),
            (
                &[("project.lua", Some(DEALS_PROJECT)), ("extra.lua", None)],
                &[],
            ),
        ],
    );
}

/// Review 8, 3.3: a syntax error leaves no names of the failed module, like a
/// cold build that never executes it.
#[test]
fn a_syntax_error_leaves_the_names_of_a_cold_build() {
    let schema = DEALS_SCHEMA.replace("return true\n", "deal:declare('x' tq.Number\nreturn true\n");
    let metrics = DEALS_METRICS.replace("Deal.amount * 2", "= 3");
    assert_steps(
        "project",
        &[
            (&deals(), &[]),
            (
                &[("schema.lua", Some(&schema))],
                &[
                    "project.lua:2 Invalid Lua syntax in module schema",
                    "schema.lua:12 Expected ) in module schema",
                    "schema.lua:12 Invalid Lua syntax in module schema",
                ],
            ),
            (&[("schema.lua", Some(DEALS_SCHEMA))], &[]),
            (
                &[("metrics.lua", Some(&metrics))],
                &[
                    "metrics.lua:6 Invalid Lua syntax in module metrics",
                    "project.lua:4 Invalid Lua syntax in module metrics",
                ],
            ),
            (&[("metrics.lua", Some(DEALS_METRICS))], &[]),
        ],
    );
}

/// Review 8, 3.2: swapping two `declare` lines changes no cell, so the
/// identity chosen for a table must not depend on the declaration order.
#[test]
fn swapping_declarations_keeps_the_identity_of_a_cold_build() {
    let project = "local tq = require('typeql')
local deals = tq.namespace('deals')
tq.use(deals)
deals.User = tq.dimension()
local user = deals.User:with_namespace(deals)
user:declare('uid', tq.String, {inverse=true})
user:declare('id', tq.Integer, {inverse=true})
local dwh = tq.namespace('dwh')
local u = deals.User:materialized_as{database='dwh', table='USERS'}
u.A = u.id
u.B = u.uid
dwh.USERS = u
deals.User:from{dwh.USERS}
return deals.User
";
    let swapped = project.replace(
        "user:declare('uid', tq.String, {inverse=true})\nuser:declare('id', tq.Integer, {inverse=true})\n",
        "user:declare('id', tq.Integer, {inverse=true})\nuser:declare('uid', tq.String, {inverse=true})\n",
    );
    assert_steps(
        "project",
        &[
            (&[("project.lua", Some(project))], &[]),
            (&[("project.lua", Some(&swapped))], &[]),
            (&[("project.lua", Some(project))], &[]),
        ],
    );
}

/// Review 7 sequences: a deleted required module, then restored.
#[test]
fn a_deleted_and_restored_module_matches_a_cold_build() {
    let a = "local tq = require('typeql')
local A = tq.namespace('A')
tq.set_default_namespace(A)
A.X = tq.dimension()
A.X.v = 1
return A.X
";
    let main = "local tq = require('typeql')
local X = require('a')
tq.use('A')
local y = X.v
return X
";
    assert_steps(
        "main",
        &[
            (&[("main.lua", Some(main)), ("a.lua", Some(a))], &[]),
            (&[("a.lua", None)], &["main.lua:2 module 'a' not found"]),
            (&[("a.lua", Some(a))], &[]),
        ],
    );
    let main = "local tq=require('typeql')
require('rep')
local ns=tq.namespace('n')
ns.X=tq.dimension()
return ns.X
";
    let rep = "local tq = require('typeql')\nreturn true\n";
    assert_steps(
        "main",
        &[
            (&[("main.lua", Some(main)), ("rep.lua", Some(rep))], &[]),
            (&[("rep.lua", Some("error('boom')\n"))], &["rep.lua:1 boom"]),
            (&[("rep.lua", None)], &["main.lua:2 module 'rep' not found"]),
            (&[("rep.lua", Some(rep))], &[]),
        ],
    );
}

/// A `from` on a union of bases (review 8, step 2.3) follows its target view
/// by Name: a metric published on the union by another module changes the
/// view without re-executing the `from` module, and the warm build equals a
/// cold one, whole.
#[test]
fn a_union_from_follows_a_changed_view_like_a_cold_build() {
    let main = "require('schema')\nrequire('label')\nreturn require('recovery')\n";
    let schema = "local tq=require('typeql')
local deals=tq.namespace('deals')
tq.use(deals)
deals.User=tq.dimension()
deals.Bot=tq.dimension()
local User,Bot=deals.User,deals.Bot
User:with_namespace(deals):declare('id',tq.Integer,{inverse=true})
Bot:with_namespace(deals):declare('id',tq.Integer,{inverse=true})
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id
dwh.USERS=u
local b=Bot:materialized_as{database='dwh',table='BOTS'}
b.BOT_ID=b.id
dwh.BOTS=b
deals.Actor=tq.one_of{User,Bot}
local Actor=deals.Actor
local t=Actor:materialized_as{database='dwh',table='ACTORS'}
t.KIND=Actor:case{{Actor:is(User),'u'},{Actor:is(Bot),'b'}}
t.ID=Actor:case{{Actor:is(User),User.id},{Actor:is(Bot),Bot.id}}
dwh.ACTORS=t
return true
";
    let recovery = "local tq=require('typeql')
local deals=tq.use('deals')
local dwh=tq.namespace('dwh')
deals.User:from{dwh.USERS}
deals.Bot:from{dwh.BOTS}
deals.Actor:from{dwh.ACTORS}
return deals.Actor
";
    let unlabelled = "return true\n";
    let labelled = "local tq=require('typeql')
local deals=tq.namespace('deals')
local Actor=deals.Actor
Actor:with_namespace(deals).label=Actor:case{{Actor:is(deals.User),'user'},{Actor:is(deals.Bot),'bot'}}
return true
";
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("schema.lua", Some(schema)),
                    ("label.lua", Some(unlabelled)),
                    ("recovery.lua", Some(recovery)),
                ],
                &[],
            ),
            (&[("label.lua", Some(labelled))], &[]),
            (&[("label.lua", Some(unlabelled))], &[]),
        ],
    );
}

#[test]
fn retiring_an_old_factory_caller_precedes_rebuilding_the_new_caller() {
    let factory = "local tq = require('typeql')
local ns = tq.namespace('switched')
return function()
    ns.Item = tq.dimension()
    return true
end
";
    let updated = format!("local updated = {{}}\n{factory}");
    let caller = "local make = require('factory')\nreturn make()\n";
    for (before, after) in [
        ("return require('old_view')", "return require('new_view')"),
        (
            "local old = true\nif old then return require('old_view') end\nreturn require('new_view')",
            "local old = false\nif old then return require('old_view') end\nreturn require('new_view')",
        ),
        ("return require('old_' .. 'view')", "return require('new_' .. 'view')"),
        (
            "local function dead() require('old_view') end\nreturn require('old_view')",
            "local function dead() require('old_view') end\nreturn require('new_view')",
        ),
    ] {
        assert_steps(
            "main",
            &[
                (
                    &[
                        ("main.lua", Some(before)),
                        ("old_view.lua", Some(caller)),
                        ("new_view.lua", Some(caller)),
                        ("factory.lua", Some(factory)),
                    ],
                    &[],
                ),
                (
                    &[
                        ("main.lua", Some(after)),
                        ("factory.lua", Some(&updated)),
                    ],
                    &[],
                ),
            ],
        );
    }
}

/// A module that fails after its declarations were flushed (by a
/// `require`): a publication of an earlier module on its dimension, read
/// without `tq.use`, inherits the module's cause and reports nothing of its
/// own (no `no namespace export A.X`).
#[test]
fn a_reader_of_a_failed_module_reports_only_the_cause() {
    let a = "local tq=require('typeql')
local A=tq.namespace('A')
A.X=tq.dimension()
A.X:with_namespace(A):declare('v',tq.Number)
require('c')
return true
";
    let failing = a.replace("return true\n", "error('boom')\n");
    let b = "local tq=require('typeql')
local Y=tq.namespace('A').X:with_namespace(tq.namespace('B'))
Y.k=1
return true
";
    let main = "local tq=require('typeql')
require('b')
require('a')
return tq.namespace('A').X
";
    assert_steps(
        "main",
        &[
            (
                &[
                    ("main.lua", Some(main)),
                    ("a.lua", Some(a)),
                    ("b.lua", Some(b)),
                    ("c.lua", Some("return true\n")),
                ],
                &[],
            ),
            (&[("a.lua", Some(&failing))], &["a.lua:6 boom"]),
            (&[("a.lua", Some(a))], &[]),
        ],
    );
}
