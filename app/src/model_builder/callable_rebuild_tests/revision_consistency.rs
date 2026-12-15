//! A source site, a published formula and a SQL result should all identify
//! the same metric. Both candidates have the same type, so comparing type
//! labels alone would miss a wrong choice.
use super::*;
use crate::{
    platform::file_uri,
    saved::{EditorOperation, EditorRead},
    syntax::{self, Position},
};
use typeql_core::{
    read_model::{CellName, CellNameKey, CellUser, InspectTarget, Inspection, InventoryScope},
    PublishedModel,
};

const SCHEMA: &str = r#"
local n = tq.namespace('shop')
local a = tq.namespace('a')
local b = tq.namespace('b')
n.User = tq.dimension()
n.User:with_namespace(n):declare('id', tq.Integer, {inverse=true})
n.User:with_namespace(a):declare('code', tq.Integer)
n.User:with_namespace(b):declare('code', tq.Integer)
n.Deal = tq.dimension()
n.Deal:with_namespace(n):declare('id', tq.Integer, {inverse=true})
n.Deal:with_namespace(a):declare('buyer', n.User)
"#;

const STORAGE: &str = r#"
local n = tq.use('shop')
local a = tq.use('a', {only={'buyer'}})
local b = tq.namespace('b')
local w = tq.namespace('warehouse')
local u = n.User:materialized_as{database='fixture', table='PEOPLE'}
u.ID = u.id
u.ALPHA = n.User:with_namespace(a).code
u.BETA = n.User:with_namespace(b).code
w.Users = u
local d = n.Deal:materialized_as{database='fixture', table='DEALS'}
d.ID = d.id
d.BUYER = d.buyer.id
w.Deals = d
"#;

const VIEW: &str = r#"
local Deals = tq.namespace('shop').Deal
local a = tq.namespace('a')
tq.use(a, {only={'buyer'}})
local b = tq.use('b')
local out = Deals:with_namespace(tq.namespace('report'))
out.first = Deals:with_namespace(a).buyer.code
out.second = Deals.buyer:with_namespace(a).code
local function pick(u) return u.code end
out.via_a = pick(Deals.buyer:with_namespace(a))
out.via_b = pick(Deals.buyer:with_namespace(b))
return out
"#;

// Follow published cell edges only. Name subscriptions can also include
// candidates which were considered but never selected.
fn consumers(model: &PublishedModel, declaration: &CellName) -> BTreeSet<String> {
    let mut pending = vec![declaration.cell];
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        let cell = id.to_string();
        if !seen.insert(cell.clone()) {
            continue;
        }
        let Inspection::Cell(Some(inspected)) =
            model.inspect(InspectTarget::Cell { cell }).unwrap()
        else {
            panic!("missing published cell {id}");
        };
        for user in inspected.users {
            if let CellUser::Cell(user) = user {
                pending.push(user);
            }
        }
    }
    seen
}

fn definition(builder: &ModelBuilder, path: &Path, source: &str, prefix: &str) -> Value {
    let (line, text) = source
        .lines()
        .enumerate()
        .find(|(_, text)| text.trim_start().starts_with(prefix))
        .unwrap();
    let character = text[..text.rfind("code").unwrap()].encode_utf16().count();
    let probe = syntax::hover(source, Position { line, character })
        .unwrap()
        .unwrap();
    let read =
        EditorRead::hover_or_definition(EditorOperation::Definition, &probe, path, source, None);
    let SavedReply::Editor(location) = builder
        .execute_saved(SavedRequest::Editor(read), || false)
        .unwrap()
    else {
        panic!("expected editor reply");
    };
    location
}

fn selections(project: &mut Project, first: &str, shared_site: Option<&str>) -> [String; 4] {
    let path = project.root.join("project.lua");
    let source = fs::read_to_string(&path).unwrap();
    let builder = project.model();
    let model = builder.host.published().unwrap();
    let names = model.names().unwrap();
    let find = |ns: &str, metric: &str| {
        let (_, _, candidate) = names
            .iter()
            .find(|(scope, name, _)| {
                matches!(scope, InventoryScope::Namespace(s) if s == ns)
                    && name.split('\0').next() == Some(metric)
            })
            .unwrap();
        candidate
    };
    let codes = ["a", "b"].map(|ns| consumers(&model, find(ns, "code")));
    let outputs =
        ["first", "second", "via_a", "via_b"].map(|key| find("report", key).cell.to_string());
    for (cell, ns) in outputs.iter().zip([first, "a", "a", "b"]) {
        assert_eq!(
            codes.each_ref().map(|set| set.contains(cell)),
            [ns == "a", ns == "b"],
            "{cell}"
        );
    }
    for (prefix, ns) in [
        ("out.first", Some(first)),
        ("out.second", Some("a")),
        ("local function pick", shared_site),
    ] {
        let location = definition(builder, &path, &source, prefix);
        if let Some(ns) = ns {
            let site = find(ns, "code").metadata.definition().unwrap();
            assert_eq!(
                location["uri"],
                file_uri(Path::new(&site.path)),
                "{prefix}: {location}"
            );
            assert_eq!(
                location["range"]["start"]["line"],
                site.line - 1,
                "{prefix}: {location}"
            );
        } else {
            assert!(location.is_null(), "ambiguous source site: {location}");
        }
    }
    outputs
}

fn compare(
    warm: &mut Project,
    phase: &str,
    first: &str,
    shared_site: Option<&str>,
    row: [i64; 4],
) -> [String; 4] {
    let mut cold = Project::new();
    for file in ["schema.lua", "storage.lua", "project.lua"] {
        fs::copy(warm.root.join(file), cold.root.join(file)).unwrap();
    }
    let (errors, query) = assert_same_builds(warm, &mut cold, phase);
    assert!(errors.is_empty(), "{phase}: {errors:?}");
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        ATTACH ':memory:' AS fixture;
        CREATE TABLE fixture.PEOPLE(ID INTEGER, ALPHA INTEGER, BETA INTEGER, REPLACEMENT INTEGER);
        INSERT INTO fixture.PEOPLE VALUES (7,11,22,33);
        CREATE TABLE fixture.DEALS(ID INTEGER, BUYER INTEGER);
        INSERT INTO fixture.DEALS VALUES (1,7);
    ",
    )
    .unwrap();
    let sql = crate::web::bind_sql(&query, &json!({"lim":"10"})).unwrap();
    let rows = db
        .prepare(&sql)
        .unwrap()
        .query_map([], |r| {
            Ok([
                r.get::<_, i64>("first")?,
                r.get("second")?,
                r.get("via_a")?,
                r.get("via_b")?,
            ])
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, [row], "{phase}: {sql}");
    let cells = selections(warm, first, shared_site);
    assert_eq!(cells, selections(&mut cold, first, shared_site), "{phase}");
    cells
}

#[test]
fn saved_edits_keep_navigation_formulas_and_sql_in_agreement() {
    let mut p = Project::new();
    p.write("schema.lua", Some(SCHEMA));
    p.write("storage.lua", Some(STORAGE));
    p.write("project.lua", Some(VIEW));
    let before = [22, 11, 11, 22];
    let initial = compare(&mut p, "initial", "b", None, before);

    let moved = format!(
        "-- new positions\n{}",
        VIEW.replace("out.first =", "  out.first   =")
    );
    p.write(
        "schema.lua",
        Some(&format!("-- moved declarations\n{SCHEMA}")),
    );
    p.write("project.lua", Some(&moved));
    let report = p.model().rebuild(|| false).unwrap();
    assert_eq!(report["attempt"]["modules_executed"], 0);
    assert_eq!(report["attempt"]["new_cells"], 0);
    assert_eq!(compare(&mut p, "trivia", "b", None, before), initial);

    let renamed = moved.replace("Deals", "Orders");
    p.write("project.lua", Some(&renamed));
    let report = p.model().rebuild(|| false).unwrap();
    assert_eq!(report["attempt"]["modules_executed"], 1);
    assert_eq!(compare(&mut p, "renamed local", "b", None, before), initial);

    p.write(
        "storage.lua",
        Some(&STORAGE.replace("u.BETA", "u.REPLACEMENT")),
    );
    let rebound = [33, 11, 11, 33];
    assert_eq!(compare(&mut p, "new binding", "b", None, rebound), initial);
    p.restart();
    assert_eq!(compare(&mut p, "reopened", "b", None, rebound), initial);

    // A real change of the selected metric must be visible even at the
    // same type. The remaining call to pick now has a unique definition.
    let changed = renamed
        .replace(
            "Orders:with_namespace(a).buyer.code",
            "Orders.buyer:with_namespace(a).code",
        )
        .replace(
            "pick(Orders.buyer:with_namespace(b))",
            "Orders.buyer:with_namespace(b).code",
        );
    p.write("project.lua", Some(&changed));
    let current = compare(
        &mut p,
        "changed selection",
        "a",
        Some("a"),
        [11, 11, 11, 33],
    );
    assert_ne!(current[0], initial[0]);
    assert_eq!(current[0], current[1]);
    assert_eq!(current[1], initial[1]);
}

fn view_checks(p: &mut Project) -> Vec<(u64, String)> {
    let mut checks: Vec<_> = p
        .model()
        .host
        .published()
        .unwrap()
        .names()
        .unwrap()
        .into_iter()
        .filter(|(scope, _, _)| {
            matches!(
                scope,
                InventoryScope::SystemKey(CellNameKey::ViewValidation { .. })
            )
        })
        .map(|(_, _, binding)| {
            (
                binding.metadata.definition().unwrap().line,
                binding.cell.to_string(),
            )
        })
        .collect();
    checks.sort();
    checks
}

#[test]
fn trivia_moves_view_diagnostics_and_preserves_every_creation_site() {
    let source =
        "local a=tq.namespace('a')\na:only{'unknown'}; a:hide{'absent'}\na:only{'unknown'}\n";
    let mut p = Project::new();
    p.write("project.lua", Some(source));
    let diagnostics = |report: &Value| {
        let mut lines: Vec<_> = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|error| error["line"].as_u64().unwrap())
            .collect();
        lines.sort();
        lines
    };
    let initial = p.model().rebuild(|| false).unwrap();
    assert_eq!(diagnostics(&initial), [2, 2, 3]);
    let mut expected = view_checks(&mut p);
    assert_eq!(expected.len(), 3);
    assert_eq!(
        expected
            .iter()
            .map(|(_, cell)| cell)
            .collect::<BTreeSet<_>>()
            .len(),
        2
    );

    let moved = format!("-- new header\n\n{source}");
    p.write("project.lua", Some(&moved));
    let updated = p.model().rebuild(|| false).unwrap();
    assert_eq!(updated["attempt"]["modules_executed"], 0);
    assert_eq!(updated["attempt"]["new_cells"], 0);
    assert_eq!(diagnostics(&updated), [4, 4, 5]);
    for (line, _) in &mut expected {
        *line += 2;
    }
    assert_eq!(view_checks(&mut p), expected);
    let mut cold = Project::new();
    cold.write("project.lua", Some(&moved));
    assert_same_builds(&mut p, &mut cold, "repeated view checks");
}

#[test]
fn a_replayed_call_and_a_fresh_call_keep_independent_view_checks() {
    let factory = r#"
local a = tq.use('a')
local fx = tq.namespace('fx')
fx.pick = function(field, value)
    a:only{field}
    return value
end
"#;
    let source = "local fx=tq.use('fx')\nfx.pick('buyer',1)\nfx.pick('code',2)\n";
    let mut p = Project::new();
    p.write("a_schema.lua", Some(SCHEMA));
    p.write("b_factory.lua", Some(factory));
    p.write("project.lua", Some(source));
    let report = p.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]));
    let before = view_checks(&mut p);
    assert_eq!(before.len(), 2);
    assert_ne!(before[0].1, before[1].1);

    p.write("project.lua", Some(&source.replace("'code',2", "'code',3")));
    let updated = p.model().rebuild(|| false).unwrap();
    assert_eq!(updated["errors"], json!([]));
    assert_eq!(updated["attempt"]["memo_hits"], 1);
    assert_eq!(view_checks(&mut p), before);

    // The original memo holds a successful view. Its check can fail and
    // later recover through the graph, independently of Lua execution.
    let without_buyer = SCHEMA.replace("n.Deal:with_namespace(a):declare('buyer', n.User)", "");
    p.write("a_schema.lua", Some(&without_buyer));
    let broken = p.model().rebuild(|| false).unwrap();
    assert_eq!(broken["attempt"]["modules_executed"], 1);
    let errors = broken["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{broken}");
    assert_eq!(errors[0]["line"], 5);
    assert!(errors[0]["message"].as_str().unwrap().contains("buyer"));

    p.write("project.lua", Some(&source.replace("'code',2", "'code',4")));
    let replay = p.model().rebuild(|| false).unwrap();
    assert_eq!(replay["attempt"]["memo_hits"], 1, "{replay}");
    assert_eq!(replay["errors"], broken["errors"]);

    p.write("a_schema.lua", Some(SCHEMA));
    let restored = p.model().rebuild(|| false).unwrap();
    assert_eq!(restored["attempt"]["modules_executed"], 1);
    assert_eq!(restored["errors"], json!([]));
    assert_eq!(view_checks(&mut p), before);
}
