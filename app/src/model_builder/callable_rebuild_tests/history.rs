//! Exercise the documented declarations through the SDK and the saved model.
use super::*;
use typeql_core::read_model::ExplorerOutput;
use typeql_core::{interrupt, PublishedModel};

mod delivery;
mod diagnostics;
mod family;
mod sql;
mod storage;
mod verification;

fn examples<const N: usize>(source: &'static str, marker: &str) -> [&'static str; N] {
    source
        .split(marker)
        .skip(1)
        .map(|block| block.split_once("```").expect("closed Lua example").0)
        .collect::<Vec<_>>()
        .try_into()
        .expect("each target example needs a test")
}

fn facts() -> [&'static str; 5] {
    examples(
        include_str!("../../../../docs/fact-contracts.md"),
        "```lua target\n",
    )
}

fn refresh() -> [&'static str; 2] {
    examples(
        include_str!("../../../../docs/materialization-refresh.md"),
        "```lua history\n",
    )
}

fn saved(p: &mut Project) -> PublishedModel {
    let builder = p.model();
    builder.wait(|| false).unwrap();
    builder.host.published().unwrap()
}

fn accepted(p: &mut Project) -> PublishedModel {
    let model = saved(p);
    let diagnostics = model.diagnostics(None).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    model
}

fn rejected(p: &mut Project, file: &str, expected: &str) -> PublishedModel {
    let model = saved(p);
    let diagnostics = model.diagnostics(None).unwrap();
    assert!(
        diagnostics.iter().any(|d| {
            d.to_string().contains(file) && d.message.to_lowercase().contains(expected)
        }),
        "expected {expected:?} in {file}: {diagnostics:?}"
    );
    model
}

fn request(p: &Project, file: &str) -> DisplayRequest {
    DisplayRequest {
        selector: DisplayTarget::File {
            path: crate::platform::normalized(&p.root.join(file)),
        },
        max_lag: None,
        scope: None,
    }
}

// Display performs type inference without requiring a physical source.
fn display(p: &mut Project, file: &str) -> Value {
    let model = accepted(p);
    let request = ExplorerRequest::Display(request(p, file));
    let ExplorerOutput::Dimension(view) =
        interrupt::with_engine_work(|| model.explorer(request)).unwrap()
    else {
        panic!("expected display for {file}");
    };
    json!(view)
}

fn column<'a>(view: &'a Value, name: &str) -> &'a Value {
    view["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("missing {name} in {view}"))
}

fn types(view: &Value, expected: &[(&str, &str)]) {
    for &(name, ty) in expected {
        let c = column(view, name);
        let parts = |s: &str| s.split(" | ").map(str::to_owned).collect::<BTreeSet<_>>();
        assert_eq!(
            parts(c["type"]["name"].as_str().unwrap()),
            parts(ty),
            "{name}"
        );
        assert_eq!(c["nullable"], ty.contains("Null"), "{name}");
    }
}

#[test]
fn documented_fields_follow_live_versions_and_conditions() {
    let [schema, imported, states, past, when] = facts();
    let mut p = Project::new();
    p.write("shop.lua", Some(schema));
    p.write("positive.lua", Some(imported));
    let modern = display(&mut p, "shop.lua");
    types(
        &modern,
        &[
            ("version", "2 | 3"),
            ("discount", "Number"),
            ("amount", "Number"),
            ("currency", "Null | String"),
            ("buyer_name", "Null | String"),
        ],
    );
    assert_eq!(column(&modern, "buyer")["nullable"], false);
    types(&display(&mut p, "positive.lua"), &[("amount", "Number")]);

    let prefix = schema.strip_suffix("return Modern\n").unwrap();
    p.write("shop.lua", Some(&format!("{prefix}\n{states}")));
    let history = display(&mut p, "shop.lua");
    assert_eq!(column(&history, "number")["nullable"], false);
    types(
        &history,
        &[
            ("version", "1 | 2 | 3 | Null"),
            ("amount", "Null | Number"),
            ("discount", "Null | Number"),
            ("currency", "Null | String"),
            ("revision", "Integer"),
        ],
    );
    for (name, nullable) in [("buyer", true), ("key", false), ("batch", false)] {
        assert_eq!(column(&history, name)["nullable"], nullable, "{name}");
    }
    p.write("shop.lua", Some(&format!("{prefix}\n{past}")));
    let snapshot = display(&mut p, "shop.lua");
    types(
        &snapshot,
        &[
            ("number", "Integer"),
            ("version", "1 | 2 | 3"),
            ("amount", "Number"),
            ("discount", "Null | Number"),
            ("currency", "Null | String"),
        ],
    );
    assert_eq!(column(&snapshot, "buyer")["nullable"], false);

    let conditional = prefix.replace("history.Deal =", &format!("{when}\nhistory.Deal ="));
    p.write(
        "shop.lua",
        Some(&format!(
            "{conditional}\nreturn Deal:filter(Deal.version:eq(3))"
        )),
    );
    types(
        &display(&mut p, "shop.lua"),
        &[
            ("version", "3"),
            ("discount", "Number"),
            ("currency", "String"),
            ("fee", "Null | Number"),
        ],
    );
    let combined = r#"
local H = history.Deal
local v3 = tq.namespace("v3")
v3:with_fields_in(v3).Deal = H:filter(H.version:eq(3)):current()
local C = v3.Deal:with_namespace(v3)
return C:filter(C.amount:gt(0)):with_namespace(v3)
"#;
    p.write("shop.lua", Some(&format!("{conditional}\n{combined}")));
    types(
        &display(&mut p, "shop.lua"),
        &[("version", "3"), ("fee", "Number")],
    );
}

#[test]
fn adding_a_live_branch_rechecks_consumers_across_restart() {
    let [schema, ..] = facts();
    let mut p = Project::new();
    let fourth = schema.replace(
        "history.Deal = tq.one_of{V1, V2, V3,",
        r#"local V4 = DealState(4)
V4:declare("buyer", identity.User)
V4:declare("amount", tq.Number)
history.Deal = tq.one_of{V4, V3, V1, V2,"#,
    );
    p.write(
        "report.lua",
        Some(
            r#"
local D = tq.use("shop").Deal
return D:filter(D.version:gte(2))
"#,
        ),
    );
    for (source, versions, discount) in [
        (schema, "2 | 3", "Number"),
        (&fourth, "2 | 3 | 4", "Null | Number"),
        (schema, "2 | 3", "Number"),
    ] {
        p.write("schema.lua", Some(source));
        types(
            &display(&mut p, "report.lua"),
            &[("version", versions), ("discount", discount)],
        );
        p.restart();
        types(
            &display(&mut p, "report.lua"),
            &[("version", versions), ("discount", discount)],
        );
    }
}

#[test]
fn own_history_key_reference_is_removed_with_its_declaring_module() {
    let mut p = Project::new();
    p.write(
        "a.lua",
        Some(
            r#"
local p = tq.use('p')
tq.set_default_namespace(p)
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V = S(1)
p.H = tq.one_of{V,S('deleted')}
p.V = V
p.Keys = p.H.key:image()
return p.H
"#,
        ),
    );
    let declaration = r#"
local p = tq.use('p')
tq.set_default_namespace(p)
p.V:declare('parent', p.Keys)
"#;
    let optional = declaration.replace("p.Keys)", "p.Keys | nil)");
    for entry in [None, Some(declaration), None, Some(optional.as_str()), None] {
        let present = entry.is_some();
        p.write("b.lua", entry);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        p.model()
            .wait(|| std::time::Instant::now() >= deadline)
            .unwrap();
        let view = display(&mut p, "a.lua");
        let parent = view["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "parent");
        assert_eq!(parent.is_some(), present, "{view}");
        if let Some(parent) = parent {
            assert_eq!(parent["nullable"], true);
        }
    }
}

#[test]
fn branch_alias_rekeys_declared_references_when_only_the_receiver_moves() {
    for target in ["q.Keys", "q.User"] {
        let mut p = Project::new();
        let receiver = r#"
local q = tq.namespace('q')
local p = tq.use('p')
tq.set_default_namespace(p)
q.User = tq.dimension{key=tq.Integer}
local U = tq.history{id = tq.Integer, revision = tq.Integer}
q.H = tq.one_of{U(1), U('deleted')}
q.Keys = q.H.key:image()
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V1,V2 = S(1),S(2)
p.H = tq.one_of{V1,V2,S('deleted')}
p.V = V1
p.C = p.H:current()
return p.C:filter(p.C.version:eq(1))
"#;
        p.write(
            "b.lua",
            Some(&format!(
                "local q=tq.namespace('q'); local p=tq.use('p'); tq.set_default_namespace(p); p.V:declare('peer',{target})"
            )),
        );
        for selected in [true, false, true] {
            let branch = if selected { "V1" } else { "V2" };
            p.write(
                "a.lua",
                Some(&receiver.replace("p.V = V1", &format!("p.V = {branch}"))),
            );
            let view = display(&mut p, "a.lua");
            let peer = column(&view, "peer");
            assert_eq!(peer["nullable"], !selected, "{target} at {branch}");
            if !selected {
                assert_eq!(peer["type"]["name"], "Null");
            }
        }
    }
}

#[test]
fn mutual_key_references_follow_branch_and_field_changes() {
    fn family(own: &str, other: &str, extra: bool) -> String {
        let version = if extra { ", S(2)" } else { "" };
        format!(
            r#"
local p = tq.use('{own}')
tq.set_default_namespace(p)
local S = tq.history{{id = tq.Integer, revision = tq.Integer}}
local V = S(1)
V:declare('peer', tq.namespace('{other}').Keys)
p.H = tq.one_of{{V, S('deleted'){version}}}
p.Keys = p.H.key:image()
p.C = p.H:current()
return p.C
"#
        )
    }

    for (a, b) in [("first", "second"), ("second", "first")] {
        let mut p = Project::new();
        p.write("a.lua", Some(&family(a, b, false)));
        for extra in [false, true, false] {
            p.write("b.lua", Some(&family(b, a, extra)));
            let view = display(&mut p, "b.lua");
            assert_eq!(column(&view, "peer")["nullable"], extra);
            assert_eq!(column(&display(&mut p, "a.lua"), "peer")["nullable"], false);
        }
        p.write("b.lua", None);
        assert!(!saved(&mut p).diagnostics(None).unwrap().is_empty());
        p.write("b.lua", Some(&family(b, a, false)));
        assert_eq!(column(&display(&mut p, "a.lua"), "peer")["nullable"], false);
    }
}

#[test]
fn explicit_currency_recovers_when_an_imported_history_field_is_withdrawn() {
    let mut p = Project::new();
    let schema = r#"
local p = tq.use('p')
tq.set_default_namespace(p)
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V, D = S(1), S('deleted')
V:declare('amount', tq.Number)
p.H = tq.one_of{V,D}
"#;
    let duplicate = schema.replace("p.H =", "V:declare('currency', tq.String)\np.H =");
    p.write(
        "a.lua",
        Some(
            r#"
local p = tq.use('p')
local q = tq.use('q')
tq.set_default_namespace(q)
local C = p.H:current()
C.currency = C.amount
q.C = C
return q.C
"#,
        ),
    );
    p.write("z.lua", Some(schema));
    types(&display(&mut p, "a.lua"), &[("currency", "Number")]);
    p.write("z.lua", Some(&duplicate));
    rejected(&mut p, "a.lua", "currency");
    p.write("z.lua", Some(schema));
    types(&display(&mut p, "a.lua"), &[("currency", "Number")]);
    p.restart();
    types(&display(&mut p, "a.lua"), &[("currency", "Number")]);
}

#[test]
fn alias_and_object_access_do_not_import_fields() {
    let [schema, imported, ..] = facts();
    let mut p = Project::new();
    let rename = |s: &str| {
        s.replace("\"history\"", "\"archive\"")
            .replace("\"identity\"", "\"known\"")
            .replace("\"shop\"", "\"sales\"")
    };
    p.write("schema.lua", Some(&rename(schema)));
    p.write(
        "aliases.lua",
        Some("local a=tq.namespace('aliases'); a.Purchase=tq.namespace('archive').Deal"),
    );
    let via_alias = rename(imported)
        .replace("archive", "aliases")
        .replace("states.Deal", "states.Purchase");
    p.write("report.lua", Some(&via_alias));
    let before = display(&mut p, "report.lua");
    p.write(
        "report.lua",
        Some(&via_alias.replace(
            "tq.use(\"sales\")",
            "tq.set_default_namespace(tq.namespace('sales'))",
        )),
    );
    rejected(&mut p, "report.lua", "amount");
    p.write("report.lua", Some(&rename(imported)));
    let direct = display(&mut p, "report.lua");
    assert_eq!(
        column(&before, "amount")["cell"],
        column(&direct, "amount")["cell"]
    );
}

const FAMILY: &str = r#"
local n = tq.use("domain")
tq.set_default_namespace(n)
local S = tq.history{id=tq.Integer, revision=tq.Integer}
local V, D = S(1), S("deleted")
"#;

#[test]
fn invalid_histories_and_derived_declarations_have_local_diagnostics() {
    let mut p = Project::new();
    let valid = "n.H=tq.one_of{V,D}; n.C=n.H:current()";
    for ty in ["tq.Time", "tq.String", "tq.Integer"] {
        let source = FAMILY.replace("revision=tq.Integer", &format!("revision={ty}"));
        p.write("schema.lua", Some(&format!("{source}{valid}")));
        accepted(&mut p);
    }
    for ty in [
        "tq.Unit",
        "tq.Number",
        "tq.Bool",
        "tq.Date",
        "tq.product{tenant=tq.String,seq=tq.Integer}",
        "tq.product(tq.Integer,tq.String)",
        "tq.product{tenant=tq.String}",
    ] {
        let source = FAMILY.replace("id=tq.Integer", &format!("id={ty}"));
        p.write("schema.lua", Some(&format!("{source}{valid}")));
        accepted(&mut p);
    }
    for (param, invalid, expected) in [
        ("id=tq.Integer", "id=tq.Integer | nil", "id"),
        ("id=tq.Integer", "id=tq.String | tq.Integer", "id"),
        (
            "id=tq.Integer",
            "id=tq.product{tenant=tq.String,seq=tq.product{x=tq.Integer}}",
            "id",
        ),
        (
            "id=tq.Integer",
            "id=tq.product{tenant=tq.String,seq=tq.Integer | nil}",
            "id",
        ),
        (
            "revision=tq.Integer",
            "revision=tq.Integer | nil",
            "revision",
        ),
        ("revision=tq.Integer", "revision=tq.Bool", "revision"),
        (
            "revision=tq.Integer",
            "revision=tq.String | tq.Integer",
            "revision",
        ),
        (
            "revision=tq.Integer",
            "revision=tq.product(tq.Integer,tq.Integer)",
            "revision",
        ),
        ("S(1)", "S(0)", "history"),
        ("S(1)", "S(-1)", "history"),
        ("S(1)", "S(1.5)", "history"),
        ("S(1)", "S('1')", "history"),
    ] {
        let source = FAMILY.replace(param, invalid);
        p.write("schema.lua", Some(&format!("{source}{valid}")));
        rejected(&mut p, "schema.lua", expected);
    }
    for (body, expected) in [
        ("n.H=tq.one_of{V,S(2)}; n.C=n.H:current()", "history"),
        ("n.H=tq.one_of{V,S(1),D}", "history"),
        ("n.H=tq.one_of{V,D,S('deleted')}", "history"),
        (
            "local T=tq.history{id=tq.Integer,revision=tq.Integer}; n.H=tq.one_of{V,T(2),D}",
            "history",
        ),
        (
            "D:declare('payload', tq.String); n.H=tq.one_of{V,D}",
            "deleted",
        ),
        (
            "V:declare('version', tq.String); n.H=tq.one_of{V,D}",
            "version",
        ),
        (
            "n.H=tq.one_of{V,D}; n.H:declare('payload', tq.String)",
            "declare",
        ),
        (
            "n.H=tq.one_of{V,D}; n.C=n.H:current(); n.C:declare('payload',tq.String)",
            "declare",
        ),
        (
            "n.H=tq.one_of{V,D}; n.C=n.H:current(); n.C.bad=n.C.batch",
            "batch",
        ),
        (
            "n.H=tq.one_of{V,D}; n.C=n.H:current(); n.C.bad=n.C.revision",
            "revision",
        ),
        (
            "n.A=tq.dimension{key=tq.Integer}; n.B=tq.dimension{key=tq.Integer}; n.C=tq.one_of{n.A,n.B}:current()",
            "current",
        ),
    ] {
        p.write("schema.lua", Some(&format!("{FAMILY}{body}")));
        rejected(&mut p, "schema.lua", expected);
    }
    p.write("schema.lua", Some(&format!("{FAMILY}{valid}")));
    accepted(&mut p);
}

#[test]
fn raw_id_is_invertible_on_known_keys_but_can_repeat_on_states() {
    let source = format!("{FAMILY}n.H=tq.one_of{{V,D}}; n.K=n.H.key:image()\n");
    let mut p = Project::new();
    for target in ["n.K", "n.H", "n.K"] {
        let key = if target == "n.H" { "n.H.key.id.key[1]" } else { "n.K.id.key[1]" };
        let resolve = format!("{source}n.H.owner={key}:inverse(n.H.key.id.key[1])");
        p.write("schema.lua", Some(&resolve));
        if target == "n.H" {
            rejected(&mut p, "schema.lua", "invertible");
        } else {
            accepted(&mut p);
        }
    }
}

#[test]
fn a_present_latest_state_reads_its_metrics_without_a_missing_row() {
    let mut p = Project::new();
    p.write(
        "shop.lua",
        Some(
            r#"
local h = tq.namespace("history")
local shop = tq.namespace("shop")
local fields = tq.namespace("fields")
tq.set_default_namespace(shop)
tq.use(shop)
local Profile = tq.history{id = tq.String, revision = tq.Integer}
local V1, V2, Bad = Profile(1), Profile(2), Profile("error")
h:with_fields_in(fields).Users = tq.one_of{V1, V2, Bad, Profile("deleted")}
local H = h.Users:with_namespace(fields)
H.version_code = H.version:coalesce(-1)
shop.State = h.Users:known()
local State = shop.State
local row = State.latest:with_namespace(fields)
-- Without a history `latest` is null, and so is everything read on it.
State.anywhere = row.version_code
State.revision_anywhere = row.revision
-- Where `latest` is present it is a state of the history (semantics §4.4).
State.code = State:case{{State.latest:is(), 0}, default = row.version_code}
State.same = State:case{{State.latest:is_not(), row.version_code}, default = 0}
State.last = State:case{{State.latest:is(), 0}, default = row.revision}
return State
"#,
        ),
    );
    types(
        &display(&mut p, "shop.lua"),
        &[
            ("anywhere", "-1 | -2 | 1 | 2 | Null"),
            ("revision_anywhere", "Integer | Null"),
            ("code", "-1 | -2 | 0 | 1 | 2"),
            ("same", "-1 | -2 | 0 | 1 | 2"),
            ("last", "Integer"),
        ],
    );
}

#[test]
fn a_latest_state_proven_on_a_branch_reads_the_fields_of_that_branch() {
    let mut p = Project::new();
    p.write(
        "shop.lua",
        Some(
            r#"
local h = tq.namespace("history")
local shop = tq.namespace("shop")
tq.set_default_namespace(shop)
tq.use(shop)
local Profile = tq.history{id = tq.String, revision = tq.Integer}
local V1, V2, Bad = Profile(1), Profile(2), Profile("error")
V1:declare("stamp", tq.Integer)
V2:declare("platform", tq.String)
Bad:declare("platform", tq.String | nil)
h.Users = tq.one_of{V1, V2, Bad, Profile("deleted")}
shop.State = h.Users:known()
local State = shop.State
local row = State.latest
State.anywhere = row.platform
-- A state of the second version has its required field (semantics §3.2,
-- rules 2 and 7; §4.4) and no field of the first.
State.platform = State:case{{row:is(V2), row.platform}, default = "none"}
State.tag = State:case{{row:is(V2), row.version}, default = 0}
State.stamp = State:case{{row:is(V1), row.stamp}, default = 0}
State.live = State:case{{row:is(V1, V2), row.version}, default = 0}
-- The error branch still admits a missing platform.
State.other = State:case{{row:is(V2), "new"}, {row:is_not(), row.platform}, default = "none"}
return State
"#,
        ),
    );
    types(
        &display(&mut p, "shop.lua"),
        &[
            ("anywhere", "String | Null"),
            ("platform", "String"),
            ("tag", "0 | 2"),
            ("stamp", "Integer"),
            ("live", "0 | 1 | 2"),
            ("other", "String | Null"),
        ],
    );
}

#[test]
fn a_named_key_role_is_read_through_a_reference_built_before_its_history() {
    let mut p = Project::new();
    // The reader is built first: its key read is normalized when the
    // history arrives, exactly as a constructor would build it.
    p.write(
        "a_reader.lua",
        Some(
            r#"
local h = tq.use("history")
local out = h.Order:with_namespace(tq.file_namespace("report"))
out.shop = h.Order.item.id.key.shop
out.sku = h.Order.item.id.key.sku
out.required = h.Order.main.id.key.sku
return out
"#,
        ),
    );
    p.write(
        "z_history.lua",
        Some(
            r#"
local h = tq.namespace("history")
tq.use(h)
tq.set_default_namespace(h)
local Item = tq.history{id = tq.product{shop = tq.String, sku = tq.Integer}, revision = tq.Integer}
h.Items = tq.one_of{Item(1), Item("deleted")}
h.Key = h.Items:known()
h.Order = tq.dimension{key = tq.Integer}
h.Order:declare("item", h.Key | nil)
h.Order:declare("main", h.Key)
"#,
        ),
    );
    types(
        &display(&mut p, "a_reader.lua"),
        &[
            ("shop", "String | Null"),
            ("sku", "Integer | Null"),
            ("required", "Integer"),
        ],
    );
}

#[test]
fn a_key_position_on_bases_with_keys_of_different_length_names_each_base() {
    let mut p = Project::new();
    p.write(
        "sides.lua",
        Some(
            r#"
local s = tq.namespace("s")
tq.use(s)
tq.set_default_namespace(s)
s.Shop = tq.dimension{key = tq.Integer}
s.Pair = tq.dimension{key = tq.String * tq.Integer}
s.Side = tq.dimension{key = tq.Integer}
s.Side:declare("shop", s.Shop | nil)
s.Side:declare("pair", s.Pair | nil)
s.Side.owner = s.Side.shop:is_not():choose(s.Side.shop, s.Side.pair)
s.Side.second = s.Side.owner.id.key[2]
"#,
        ),
    );
    let model = rejected(&mut p, "sides.lua", "common flat layout");
    let diagnostics = model.diagnostics(None).unwrap();
    assert!(
        diagnostics.iter().any(|d| {
            d.message.contains("s.Shop has 1 position") && d.message.contains("s.Pair has 2 positions")
        }),
        "{diagnostics:?}"
    );
}
