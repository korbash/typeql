use super::*;

const FILE: &str = "lua/sample/project.lua";

// An editor request can start a subsequent no-op attempt. Snapshot the
// attempt that rebuilt the changed file before inspecting its publication.
fn rebuild_access(worker: &Worker, path: &Path) -> Value {
    let runtime = worker.runtime.as_ref().unwrap();
    runtime.did_save(path).unwrap();
    runtime.rebuild(|| false).unwrap()["attempt"].clone()
}

fn point(fixture: &Fixture, needle: &str) -> EditorFixture {
    let path = fixture.root.join(FILE);
    let source = fs::read_to_string(&path).unwrap();
    let offset = source
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} in {source}"));
    let prefix = &source[..offset];
    let position = Position {
        line: prefix.matches('\n').count(),
        character: prefix.rsplit('\n').next().unwrap().encode_utf16().count(),
    };
    EditorFixture {
        path,
        source,
        position,
    }
}

fn check(
    fixture: &Fixture,
    worker: &mut Worker,
    needle: &str,
    binding: &str,
    dtype: &str,
    declaration: (&str, &str),
) {
    let at = point(fixture, needle);
    let hover = at
        .clone()
        .evaluate(worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
    let text = hover["contents"]["value"].as_str().unwrap_or_default();
    assert!(
        text.contains(binding) && text.contains(dtype),
        "{needle}: {hover}"
    );
    if matches!(
        needle,
        "email\nlocal alias" | "client:with" | "contact\nlocal box"
    ) {
        assert!(!text.contains("**Imported in:**"), "{needle}: {hover}");
    }
    let definition = at
        .evaluate(worker, &fixture.root, EditorOperation::Definition, None)
        .unwrap();
    let path = fixture.root.join(declaration.0);
    let source = fs::read_to_string(&path).unwrap();
    let line = source[..source.find(declaration.1).unwrap()]
        .matches('\n')
        .count();
    assert_eq!(definition["uri"], file_uri(&path), "{needle}: {definition}");
    assert_eq!(
        definition["range"]["start"]["line"], line,
        "{needle}: {definition}"
    );
}

const MODEL: &str = r#"local s=tq.namespace('shop')
local a=tq.namespace('alpha')
local b=tq.namespace('beta')
s.User=tq.dimension{key=tq.Integer}
s.Deal=tq.dimension{key=tq.Integer}
local User=s.User
local Deal=s.Deal
Deal:with_namespace(a):declare('buyer',User)
Deal:with_namespace(b):declare('buyer',User)
User:with_namespace(a):declare('email',tq.Integer)
User:with_namespace(b):declare('email',tq.String)
tq.use(b)
"#;

const LOCAL_IMAGE: &str = r#"local shop=tq.namespace('shop')
tq.use(shop)
shop.Deal=tq.dimension{key=tq.Integer}
local Deal=shop.Deal
Deal:with_namespace(shop):declare('amount',tq.Integer)
local Days=Deal.amount:image{'a'}
Days.double=Days.a*2
local result=Days.double
"#;

#[test]
fn built_access_finds_the_exact_prepared_field_of_a_local_image() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = format!(
        "{LOCAL_IMAGE}{}",
        r#"local same=Days.a*3
Days.triple=same
Days.copy=same
local first=Days.double
local second=Days.triple
local third=Days.copy
return Days
"#
    );
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    let verify = |worker: &mut Worker| {
        for (needle, label, declaration) in [
            ("double=Days", "double", "Days.double="),
            ("triple=same", "triple", "Days.triple="),
            ("copy=same", "copy", "Days.copy="),
            ("double\nlocal same", "double", "Days.double="),
            ("double\nlocal second", "double", "Days.double="),
            ("triple\nlocal third", "triple", "Days.triple="),
            ("copy\nreturn", "copy", "Days.copy="),
        ] {
            check(
                &fixture,
                worker,
                needle,
                &format!("**Binding:** [`{label}`]"),
                "**metric:**",
                (FILE, declaration),
            );
        }
    };
    verify(&mut worker);
    fs::write(
        &file,
        source.replace("Days.double=", "-- prepared here\n\nDays.double="),
    )
    .unwrap();
    let report = rebuild_access(&worker, &file);
    assert_eq!(report["modules_executed"], 0, "{report}");
    verify(&mut worker);
}

#[test]
fn built_access_distinguishes_prepared_writes_and_plain_lua_on_one_line() {
    let fixture = Fixture::new();
    let source = format!(
        "{LOCAL_IMAGE}{}",
        r#"local Other=Deal.amount:image{'a'}
local plain={}
Days.label='text'; Other.label=false; plain.label=1
return Days
"#
    );
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    for (needle, dtype) in [("label='text'", "String"), ("label=false", "Bool")] {
        check(
            &fixture,
            &mut worker,
            needle,
            "**metric:**",
            dtype,
            (FILE, "Days.label="),
        );
    }
    let plain = point(&fixture, "label=1")
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
    assert!(plain.is_null(), "{plain}");
}

#[test]
fn built_access_keeps_prepared_aggregate_sites_after_publication() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("schema.lua"),
        include_str!("../../../examples/dimensions/schema.lua"),
    )
    .unwrap();
    fs::write(
        fixture.root.join(FILE),
        include_str!("../../../examples/dimensions/main.lua"),
    )
    .unwrap();
    let mut worker = fixture.worker();
    let key = "core.Deal:with_namespace(core).buyer:with_namespace(core).email:lower()";
    for (field, dtype, aggregate) in [
        (
            "revenue=",
            "Number",
            "core.Deal:with_namespace(core).amount:sum",
        ),
        ("deals=", "Integer", "core.Deal:count"),
    ] {
        check(
            &fixture,
            &mut worker,
            field,
            &format!("**TypeQL**\n\n    {aggregate}{{by = {key}}}\n\n"),
            &format!("**metric:** [`{dtype}`]"),
            (FILE, &format!("Sales.{field}")),
        );
    }
}

#[test]
fn built_access_keeps_distinct_sites_for_identical_prepared_descriptors() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = format!(
        "{LOCAL_IMAGE}{}",
        "local A=Deal.amount:image(); local B=Deal.amount:image(); A.total=1; B.total=1\nreturn A\n"
    );
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    let verify = |worker: &mut Worker| {
        for (needle, declaration) in [("total=1;", "A.total="), ("total=1\n", "B.total=")] {
            check(
                &fixture,
                worker,
                needle,
                "**Binding:** [`total`]",
                "**metric:**",
                (FILE, declaration),
            );
        }
    };
    verify(&mut worker);
    fs::write(&file, source.replace("; B.total", ";\nB.total")).unwrap();
    let report = rebuild_access(&worker, &file);
    assert_eq!(report["modules_executed"], 0, "{report}");
    verify(&mut worker);
}

fn local_completions(fixture: &Fixture, worker: &mut Worker, needle: &str) -> Value {
    let at = point(fixture, needle);
    let request = EditorRead::completion(
        syntax::completion(&at.source, at.position)
            .unwrap()
            .unwrap(),
        &at.path,
        &at.source,
        None,
    );
    worker
        .evaluate_saved(&fixture.root, SavedRequest::Editor(request))
        .unwrap()
        .wire()
        .unwrap()
}

#[test]
fn only_complete_histories_offer_changes_in_hover_and_completion() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join(FILE),
        r#"local n = tq.namespace("events")
tq.use(n)
tq.set_default_namespace(n)
local S = tq.history{id=tq.Integer, revision=tq.Integer}
n.Events = tq.one_of{S(1), S("deleted")}
n.Selected = n.Events:filter(n.Events.key.id.key[1]:gt(1))
n.Live = n.Events:current()
local all = n.Events:with_namespace(n) -- full
local selected = n.Selected:with_namespace(n) -- filtered
local live = n.Live:with_namespace(n) -- current
return true
"#,
    )
    .unwrap();
    let mut worker = fixture.worker();
    for (name, marker, changes, current) in [
        ("Events", "full", true, true),
        ("Selected", "filtered", false, true),
        ("Live", "current", false, false),
    ] {
        let method = format!("with_namespace(n) -- {marker}");
        let hover = fixture.hover_at(&mut worker, FILE, &format!("{name}:{method}"));
        let text = hover["contents"]["value"].as_str().expect("dimension hover");
        let reply = local_completions(&fixture, &mut worker, &method);
        let items = reply["items"].as_array().unwrap();
        for (label, expected) in [
            ("changes", changes),
            ("current", current),
            ("materialized_as", true),
        ] {
            let offered = items.iter().any(|item| item["label"] == label);
            assert_eq!(offered, expected, "{name}:{label} in {reply}");
            assert_eq!(
                text.contains(&format!("`{label}()`")),
                expected,
                "{name}: {text}"
            );
        }
    }
}

#[test]
fn built_access_keeps_both_local_receivers_of_the_same_preparation() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = format!(
        "{LOCAL_IMAGE}{}",
        r#"local A=Deal.amount:image()
local B=Deal.amount:image()
local function prepare(D) D.total=1; D.extra=2 end
prepare(A)
prepare(B)
local first=A.total
local second=B.total
return A
"#
    );
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    for needle in ["total\nlocal second", "total\nreturn"] {
        check(
            &fixture,
            &mut worker,
            needle,
            "**Binding:**",
            "**metric:**",
            (FILE, "D.total=1"),
        );
        let reply = local_completions(&fixture, &mut worker, needle);
        assert!(
            reply["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == "total"),
            "{reply}"
        );
    }
}

#[test]
fn built_access_completes_an_unresolved_local_field_from_its_receiver() {
    let fixture = Fixture::new();
    let source = format!(
        "{LOCAL_IMAGE}{}",
        "local D=Deal.amount:image()\nD.total=1; D.extra=2\nlocal value=D.tot\nreturn D\n"
    );
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    let reply = local_completions(&fixture, &mut worker, "\nreturn D");
    assert!(
        reply["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "total"),
        "{reply}"
    );
    let hover = point(&fixture, "tot\nreturn D").evaluate(
        &mut worker,
        &fixture.root,
        EditorOperation::Hover,
        None,
    );
    assert!(hover.is_err() || hover.unwrap().is_null());
}

#[test]
fn built_access_does_not_complete_from_the_largest_factory_instance() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = format!(
        "{LOCAL_IMAGE}{}",
        r#"local function prepare(extra)
  local D=Deal.amount:image()
  D.total=1
  if extra then D.extra=2 end
  local value=D.total
  return D
end
local first=prepare(false)
local second=prepare(true)
return second
"#
    );
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    let report = worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    let reply = local_completions(&fixture, &mut worker, "total\n  return");
    assert_eq!(reply, json!({"isIncomplete":false,"items":[]}));
}

#[test]
fn built_access_rejects_distinct_writes_before_the_same_last_field() {
    let fixture = Fixture::new();
    let source = format!(
        "{LOCAL_IMAGE}{}",
        r#"local A=Deal.amount:image()
local B=Deal.amount:image()
A.total=1; B.total=1
local function prepare(D) D.extra=2 end
prepare(A)
prepare(B)
local first=A.total
local second=B.total
local last=B.extra
return A
"#
    );
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    for needle in ["total\nlocal second", "total\nlocal last"] {
        let at = point(&fixture, needle);
        let hover = at
            .clone()
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        let text = hover["contents"]["value"].as_str().unwrap();
        assert!(
            text.contains("**metric:**") && !text.contains("**Binding:**"),
            "{hover}"
        );
        let definition = at
            .evaluate(&mut worker, &fixture.root, EditorOperation::Definition, None)
            .unwrap();
        assert!(definition.is_null(), "{definition}");
    }
    check(
        &fixture,
        &mut worker,
        "extra\nreturn",
        "**Binding:**",
        "**metric:**",
        (FILE, "D.extra=2"),
    );
}

#[test]
fn built_access_requires_a_unique_write_across_local_and_public_receivers() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let local = format!(
        "{LOCAL_IMAGE}{}",
        "tq.set_default_namespace(shop)\nlocal function put(D) D.caption=1 end\nput(Days)\n"
    );
    fs::write(&file, format!("{local}put(Deal)\n")).unwrap();
    let mut worker = fixture.worker();
    for operation in [EditorOperation::Hover, EditorOperation::Definition] {
        let answer = point(&fixture, "caption=1")
            .evaluate(&mut worker, &fixture.root, operation, None)
            .unwrap();
        assert!(answer.is_null(), "{answer}");
    }
    fs::write(&file, &local).unwrap();
    rebuild_access(&worker, &file);
    check(
        &fixture,
        &mut worker,
        "caption=1",
        "**Binding:** [`caption`]",
        "**metric:**",
        (FILE, "D.caption="),
    );
}

#[test]
fn built_access_indexes_preparation_in_the_writer_file_and_retires_its_sites() {
    let fixture = Fixture::new();
    let writer = "local ns=tq.namespace('writer')\nns.put=function(D) D.caption=1 end\n";
    fs::write(fixture.root.join(FILE), writer).unwrap();
    let caller = fixture.root.join("caller.lua");
    let called = format!("{LOCAL_IMAGE}tq.namespace('writer').put(Days)\nreturn Days\n");
    fs::write(&caller, &called).unwrap();
    let mut worker = fixture.worker();
    let verify = |worker: &mut Worker| {
        check(
            &fixture,
            worker,
            "caption=1",
            "**Binding:** [`caption`]",
            "**metric:**",
            (FILE, "D.caption="),
        );
    };
    verify(&mut worker);
    fs::write(&caller, LOCAL_IMAGE).unwrap();
    rebuild_access(&worker, &caller);
    let answer = point(&fixture, "caption=1")
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None,
        )
        .unwrap();
    assert!(answer.is_null(), "{answer}");
    fs::write(&caller, &called).unwrap();
    rebuild_access(&worker, &caller);
    verify(&mut worker);
}

#[test]
fn built_access_does_not_guess_between_identical_local_image_descriptors() {
    let fixture = Fixture::new();
    let source = format!(
        "{LOCAL_IMAGE}{}",
        r#"local Other=Deal.amount:image{'a'}
Other.double=Other.a*2
local another=Other.double
return Days
"#
    );
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    let definition = point(&fixture, "double\nlocal Other")
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None,
        )
        .unwrap();
    assert!(definition.is_null(), "{definition}");
}

#[test]
fn split_declaration_tokens_keep_definition_and_source_on_the_same_publication() {
    use super::formula_views::{address_in, open};

    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = MODEL
        .replace("dimension()\ns.Deal", "dimension(); s.Deal")
        .replace("tq.Integer)\nUser", "tq.Integer); User")
        + r#"tq.set_default_namespace(s)
tq.use(s)
Deal.a=1; Deal.b=2
local first=Deal:with_namespace(a).buyer.email
local second=Deal.b
"#;
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    let beta = "User:with_namespace(b):declare('email',tq.String)";
    check(
        &fixture,
        &mut worker,
        "email\nlocal second",
        "beta.email",
        "String",
        (FILE, beta),
    );
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let before = host.published().unwrap().cells().unwrap();
    let addresses = [
        (address_in(&host, "beta", "email"), beta),
        (address_in(&host, "shop", "b"), "Deal.b=2"),
        (address_in(&host, "shop", "Deal"), "s.Deal=tq.dimension{key=tq.Integer}"),
    ];
    for (address, _) in &addresses {
        let opened = open(&fixture, &mut worker, address, Some("source"));
        assert!(opened["document"].get("sourceCode").is_none(), "{opened}");
    }

    let split = source.replace("; ", ";\n");
    fs::write(&file, &split).unwrap();
    let report = rebuild_access(&worker, &file);
    assert_eq!(report["modules_executed"], 0);
    assert_eq!(host.published().unwrap().cells().unwrap(), before);
    let cold = Fixture::new();
    fs::write(cold.root.join(FILE), &split).unwrap();
    let mut clean = cold.worker();
    for (project, reader) in [(&fixture, &mut worker), (&cold, &mut clean)] {
        check(
            project,
            reader,
            "email\nlocal second",
            "beta.email",
            "String",
            (FILE, beta),
        );
        check(
            project,
            reader,
            "b\n",
            "shop.b",
            "Number",
            (FILE, "Deal.b=2"),
        );
        let host = reader.runtime.as_ref().unwrap().host.clone();
        for (address, expected) in &addresses {
            let current = address_in(
                &host,
                address["namespace"].as_str().unwrap(),
                address["name"].as_str().unwrap(),
            );
            assert_eq!(current, *address);
            let opened = open(project, reader, address, Some("source"));
            let snippet = &opened["document"]["sourceCode"];
            let line = split[..split.find(*expected).unwrap()]
                .matches('\n')
                .count()
                + 1;
            assert_eq!(snippet["code"], *expected, "{opened}");
            assert_eq!(snippet["line"], line);
        }
    }
}

#[test]
fn built_access_uses_each_field_token_and_the_selected_declaration() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = format!(
        "{MODEL}{}",
        r#"local hint='👤'; local first=Deal:with_namespace(a).buyer.email; local second=Deal.buyer:with_namespace(a).email
local alias=first
local label=Deal:with_namespace(a:only{'buyer'}:rename{buyer='client'}).client:with_namespace(b:only{'email'}:rename{email='contact'}).contact
local box={email=first}
local copy=box.email
"#
    );
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    let a = (FILE, "User:with_namespace(a):declare");
    let b = (FILE, "User:with_namespace(b):declare");
    check(
        &fixture,
        &mut worker,
        "email; local",
        "beta.email",
        "String",
        b,
    );
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let before = host.published().unwrap().cells().unwrap();
    let calls = host.stats().unwrap()["calls"].clone();
    for (needle, binding, dtype, declaration) in [
        ("email\nlocal alias", "alpha.email", "Integer", a),
        ("first=Deal", "beta.email", "String", b),
        ("second=Deal", "alpha.email", "Integer", a),
        ("alias=first", "beta.email", "String", b),
        ("contact\nlocal box", "beta.email", "String", b),
        (
            "client:with",
            "alpha.buyer",
            "User",
            (FILE, "Deal:with_namespace(a):declare"),
        ),
    ] {
        check(&fixture, &mut worker, needle, binding, dtype, declaration);
    }
    assert_eq!(
        host.stats().unwrap()["calls"],
        calls,
        "editor reads ran Lua"
    );
    assert_eq!(host.published().unwrap().cells().unwrap(), before);
    let changed = format!(
        "-- 👤\n{}",
        source.replace(".buyer.email;", ".buyer\n   .email;")
    );
    fs::write(&file, changed).unwrap();
    let report = rebuild_access(&worker, &file);
    check(
        &fixture,
        &mut worker,
        "email; local",
        "beta.email",
        "String",
        b,
    );
    check(
        &fixture,
        &mut worker,
        "email\nlocal alias",
        "alpha.email",
        "Integer",
        a,
    );
    assert_eq!(host.published().unwrap().cells().unwrap(), before);
    assert_eq!(report["modules_executed"], 0);
}

#[test]
fn built_access_does_not_depend_on_the_ambiguity_of_a_possible_next_step() {
    let fixture = Fixture::new();
    let source = format!(
        "{MODEL}tq.use(a)\nlocal value=Deal:with_namespace(a).buyer:with_namespace(b).email\n"
    );
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    check(
        &fixture,
        &mut worker,
        "buyer:with",
        "alpha.buyer",
        "User",
        (FILE, "Deal:with_namespace(a):declare"),
    );
    check(
        &fixture,
        &mut worker,
        "email\n",
        "beta.email",
        "String",
        (FILE, "User:with_namespace(b):declare"),
    );
}

#[test]
fn built_access_distinguishes_multiple_executions_and_retires_old_sites() {
    let fixture = Fixture::new();
    let file = fixture.root.join(FILE);
    let source = format!(
        "{MODEL}{}",
        r#"local function pick(u) return u.email end
local one=pick(User:with_namespace(a))
local two=pick(User:with_namespace(b))
"#
    );
    fs::write(&file, &source).unwrap();
    let mut worker = fixture.worker();
    let ambiguous = point(&fixture, "email end");
    for operation in [EditorOperation::Hover, EditorOperation::Definition] {
        assert!(ambiguous
            .clone()
            .evaluate(&mut worker, &fixture.root, operation, None)
            .unwrap()
            .is_null());
    }
    let one = source.replace(
        "two=pick(User:with_namespace(b))",
        "two=pick(User:with_namespace(a))",
    );
    fs::write(&file, &one).unwrap();
    publish_saved_change(&worker, &file).unwrap();
    check(
        &fixture,
        &mut worker,
        "email end",
        "alpha.email",
        "Integer",
        (FILE, "User:with_namespace(a):declare"),
    );
    assert!(ambiguous
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap()
        .is_null());

    let ready = point(&fixture, "email end");
    let cancel = Arc::new(AtomicBool::new(true));
    worker.set_cancellation(cancel.clone());
    let failed = ready
        .clone()
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None);
    assert!(failed.is_err());
    cancel.store(false, Ordering::Release);
    let broken = one.replace("return u.email", "return u.absent");
    fs::write(&file, broken).unwrap();
    publish_saved_change(&worker, &file).unwrap();
    let failed = point(&fixture, "absent end").evaluate(
        &mut worker,
        &fixture.root,
        EditorOperation::Hover,
        None,
    );
    assert!(failed.is_err() || failed.unwrap().is_null());
    assert!(ready
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None
        )
        .unwrap()
        .is_null());
}

const ACTORS: &str = r#"local s=tq.namespace('actors')
tq.set_default_namespace(s)
s.User=tq.dimension{key=tq.Integer}
s.Bot=tq.dimension{key=tq.Integer}
s.Deal=tq.dimension{key=tq.Integer}
local User, Bot, Deal=s.User, s.Bot, s.Deal
User:declare('name',tq.String)
Bot:declare('name',tq.Integer)
Deal:declare('buyer',User|Bot|nil)
Deal:declare('amount',tq.Integer)
"#;

#[test]
fn built_access_follows_only_its_case_operand_across_provider_edits() {
    const PROVIDER: &str = "schema.lua";
    let schema = ACTORS;
    let consumer = r#"local s=tq.use('actors')
local Deal, User, Bot=s.Deal, s.User, s.Bot
local text=Deal:case{{Deal.buyer:is(User), Deal.buyer.name},default='bot'}
local upper=Deal:case{{Deal.buyer:is(User), Deal.buyer.name:upper()},default='bot'}
local count=Deal:case{{Deal.buyer:is(Bot), Deal.buyer.name + 1},default=0}
local nested=Deal:case{{Deal.buyer:is(User), Deal:case{{Deal.amount:gt(2), Deal.buyer.name},default='inner'}},default='bot'}
"#;
    let fixture = Fixture::new();
    let path = fixture.root.join(PROVIDER);
    fs::write(&path, schema).unwrap();
    fs::write(fixture.root.join(FILE), consumer).unwrap();
    let mut worker = fixture.worker();
    let check_branch = |worker: &mut Worker, number: &str| {
        for needle in ["name},default", "name:upper", "name},default='inner'"] {
            check(
                &fixture,
                worker,
                needle,
                "actors.name",
                "String",
                (PROVIDER, "User:declare"),
            );
        }
        check(
            &fixture,
            worker,
            "name + 1",
            "actors.name",
            number,
            (PROVIDER, "Bot:declare"),
        );
        let buyer = point(&fixture, "buyer.name},default")
            .evaluate(worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        let text = buyer["contents"]["value"].as_str().unwrap();
        let result = text.lines().next().unwrap();
        assert!(
            result.contains("User") && !result.contains("Bot") && !result.contains("Null"),
            "{buyer}"
        );
    };
    check_branch(&mut worker, "Integer");
    let count = fixture.builds();
    fs::write(&path, schema.replace("tq.Integer", "tq.Number")).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    check_branch(&mut worker, "Number");
    assert_eq!(fixture.builds(), count);
}

#[test]
fn built_access_keeps_the_outer_case_when_a_valid_inner_case_later_needs_its_guard() {
    const PROVIDER: &str = "schema.lua";
    let consumer = r#"local s=tq.use('actors')
local Deal,User=s.Deal,s.User
local nested=Deal:case{{Deal.buyer:is(User), Deal:case{{Deal.amount:gt(2), Deal.buyer.name},default='inner'}},default='bot'}
"#;
    let verify = |fixture: &Fixture, worker: &mut Worker| {
        check(
            fixture,
            worker,
            "name},default",
            "actors.name",
            "String",
            (PROVIDER, "User:declare"),
        );
    };
    let fixture = Fixture::new();
    let provider = fixture.root.join(PROVIDER);
    fs::write(&provider, ACTORS.replace("User|Bot|nil", "User")).unwrap();
    fs::write(fixture.root.join(FILE), consumer).unwrap();
    let mut worker = fixture.worker();
    verify(&fixture, &mut worker);
    let builds = fixture.builds();
    fs::write(&provider, ACTORS).unwrap();
    publish_saved_change(&worker, &provider).unwrap();
    verify(&fixture, &mut worker);
    assert_eq!(
        fixture.builds(),
        builds,
        "the consumer unexpectedly replayed"
    );

    let cold = Fixture::new();
    fs::write(cold.root.join(PROVIDER), ACTORS).unwrap();
    fs::write(cold.root.join(FILE), consumer).unwrap();
    verify(&cold, &mut cold.worker());
}

#[test]
fn built_access_checks_all_nested_arms_of_a_shared_operand() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("schema.lua"),
        ACTORS.replace(
            "Bot:declare('name',tq.Integer)",
            "Bot:declare('name',tq.String)",
        ),
    )
    .unwrap();
    let consumer = r#"local s=tq.use('actors')
local Deal,User,Bot=s.Deal,s.User,s.Bot
local shared=Deal.buyer.name
local inner=Deal:case{{Deal.buyer:is(User),shared},{Deal.buyer:is(Bot),shared},default='other'}
local nested=Deal:case{{Deal.amount:gt(2),inner},default='other'}
"#;
    let path = fixture.root.join(FILE);
    fs::write(&path, consumer).unwrap();
    let mut worker = fixture.worker();
    for op in [EditorOperation::Hover, EditorOperation::Definition] {
        let answer = point(&fixture, "name\nlocal inner")
            .evaluate(&mut worker, &fixture.root, op, None)
            .unwrap();
        assert!(answer.is_null(), "{answer}");
    }
    let single = consumer.replace("{Deal.buyer:is(Bot),shared},", "");
    fs::write(&path, single).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    check(
        &fixture,
        &mut worker,
        "name\nlocal inner",
        "actors.name",
        "String",
        ("schema.lua", "User:declare"),
    );
}

#[test]
fn built_access_separates_repeated_and_shared_case_operands() {
    let fixture = Fixture::new();
    let source = format!(
        "{ACTORS}{}",
        r#"tq.use(s)
local function before() return Deal.buyer end
local raw=before():is(Bot)
local text=Deal:case{{Deal.buyer:is(User),before().name},default='bot'}
local function after() return Deal.buyer end
local text2=Deal:case{{Deal.buyer:is(User),after().name},default='bot'}
local raw2=after():is(Bot)
local function shared() return Deal.buyer end
local person=shared()
local raw3=person:is(Bot)
local text3=Deal:case{{Deal.buyer:is(User),person.name},default='bot'}
local function split() return Deal.buyer end
local entry=split()
local first=Deal:case{{Deal.buyer:is(User),entry.name},default='bot'}
local second=Deal:case{{Deal.buyer:is(Bot),entry.name},default=0}
local function repeated() return Deal.buyer end
local who=repeated()
local name=who.name
local same=Deal:case{{Deal.buyer:is(User),name:upper()},default='bot'}
local again=Deal:case{{Deal.buyer:is(User),name:lower()},default='bot'}
"#
    );
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    for next in ["raw=", "text2=", "person=", "entry="] {
        for op in [EditorOperation::Hover, EditorOperation::Definition] {
            let answer = point(&fixture, &format!("buyer end\nlocal {next}"))
                .evaluate(&mut worker, &fixture.root, op, None)
                .unwrap();
            assert!(answer.is_null(), "{next}: {answer}");
        }
    }
    check(
        &fixture,
        &mut worker,
        "buyer end\nlocal who=",
        "actors.buyer",
        "User",
        (FILE, "Deal:declare('buyer'"),
    );
}

#[test]
fn built_access_preserves_a_direct_read_alongside_a_memoized_case() {
    let fixture = Fixture::new();
    let provider = format!(
        "{ACTORS}{}",
        r#"tq.use(s)
s.probe=function(kind)
  local ns=tq.namespace('actors')
  local Deal, User, Bot=ns.Deal, ns.User, ns.Bot
  local function pick() return Deal.buyer end
  if kind=='raw' then
    local raw=pick():is(Bot)
  else
    local text=Deal:case{{Deal.buyer:is(User),pick().name},default='bot'}
  end
  return true
end
"#
    );
    fs::write(fixture.root.join(FILE), provider).unwrap();
    let path = fixture.root.join("caller.lua");
    let calls = "local s=tq.namespace('actors')\n";
    let direct = "s.probe('raw')\n";
    let narrowed = "s.probe('case')\n";
    fs::write(&path, format!("{calls}{direct}{narrowed}")).unwrap();
    let mut worker = fixture.worker();
    let check_mixed = |worker: &mut Worker| {
        let answer = point(&fixture, "buyer end")
            .evaluate(worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert!(answer.is_null(), "{answer}");
    };
    check_mixed(&mut worker);
    fs::write(&path, format!("{calls}{narrowed}{direct}")).unwrap();
    let report = rebuild_access(&worker, &path);
    check_mixed(&mut worker);
    assert!(
        report["memo_hits"].as_u64().unwrap_or_default() >= 2,
        "{report}"
    );
    fs::write(&path, format!("{calls}{narrowed}")).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    check(
        &fixture,
        &mut worker,
        "buyer end",
        "actors.buyer",
        "User",
        (FILE, "Deal:declare('buyer'"),
    );
}

#[test]
fn built_access_does_not_refine_an_exported_metric_in_its_caller() {
    let fixture = Fixture::new();
    let provider = format!(
        "{ACTORS}{}",
        r#"tq.use(s)
s.pick=function() local n=tq.namespace('actors'); return n.Deal.buyer end
s.box=function()
  local n=tq.namespace('actors')
  local Deal=n.Deal
  local value=Deal.buyer
  local label=Deal:case{{Deal.buyer:is(n.User),value.name},default='bot'}
  return {value=value}
end
s.invalid=function()
  local n=tq.namespace('actors')
  local person=n.Deal.buyer
  return {owner=person,value=person.name}
end
"#
    );
    fs::write(fixture.root.join(FILE), provider).unwrap();
    let path = fixture.root.join("caller.lua");
    let source = r#"local s=tq.use('actors')
local Deal,User=s.Deal,s.User
local p=s.pick()
local x=Deal:case{{p:is(User),p.name},default='bot'}
local result=s.box()
"#;
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    let check_result = |worker: &mut Worker| {
        check(
            &fixture,
            worker,
            "buyer end",
            "actors.buyer",
            "Bot",
            (FILE, "Deal:declare('buyer'"),
        );
        // The returned table keeps the direct use alongside the narrowed use.
        let answer = point(&fixture, "buyer\n  local label")
            .evaluate(worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert!(answer.is_null(), "{answer}");
    };
    check_result(&mut worker);
    fs::write(&path, format!("{source}local edited=true\n")).unwrap();
    let report = rebuild_access(&worker, &path);
    check_result(&mut worker);
    assert!(
        report["memo_hits"].as_u64().unwrap_or_default() >= 2,
        "{report}"
    );

    // A caller's guard must not pretend the unguarded exported read selected
    // a specific declaration in the factory.
    let invalid =
        "local bad=s.invalid()\nlocal y=Deal:case{{bad.owner:is(User),bad.value},default='bot'}\n";
    for edit in ["", "local another=true\n"] {
        fs::write(&path, format!("{source}{invalid}{edit}")).unwrap();
        publish_saved_change(&worker, &path).unwrap();
        let answer = point(&fixture, "name}\nend").evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None,
        );
        assert!(answer.is_err() || answer.unwrap().is_null());
    }
}

#[test]
fn built_access_keeps_caller_arguments_out_of_the_memo() {
    const PROVIDER: &str = "schema.lua";
    let fixture = Fixture::new();
    let provider = format!(
        "{ACTORS}{}",
        r#"tq.use(s)
s.touch=function(p)
  local n=tq.namespace('actors')
  local q=p:is(n.User)
  return true
end
s.show=function(p)
  local n=tq.namespace('actors')
  return n.Deal:case{{p:is(n.User),p.name},default='bot'}
end
s.keep=function(p) return {input=p} end
"#
    );
    fs::write(fixture.root.join(PROVIDER), provider).unwrap();
    let path = fixture.root.join(FILE);
    let prefix = "local s=tq.use('actors')\nlocal Deal=s.Deal\n";
    let calls = r#"local a=s.touch(Deal.buyer)
local b=s.show(Deal.buyer)
local c=s.show(Deal.buyer)
local forwarded=s.keep(Deal.buyer).input
local text=Deal:case{{forwarded:is(s.User),forwarded.name},default='bot'}
"#;
    fs::write(&path, format!("{prefix}{calls}")).unwrap();
    let mut worker = fixture.worker();
    let check_arguments = |worker: &mut Worker| {
        for needle in [
            "buyer)\nlocal b",
            "buyer)\nlocal c",
            "buyer)\nlocal forwarded",
        ] {
            check(
                &fixture,
                worker,
                needle,
                "actors.buyer",
                "Bot",
                (PROVIDER, "Deal:declare('buyer'"),
            );
        }
        // A returned Argument slot preserves the caller's Lua identity. Here
        // the argument is also narrowed after the exported call returns.
        let answer = point(&fixture, "buyer).input")
            .evaluate(worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert!(answer.is_null(), "{answer}");
    };
    check_arguments(&mut worker);
    // Move the unrelated object onto the exact token previously occupied by
    // the first argument. A memo storing the caller's location links to buyer.
    let shifted = format!("{prefix}local other,z=1,s.User\n{calls}");
    fs::write(&path, shifted).unwrap();
    let report = rebuild_access(&worker, &path);
    check_arguments(&mut worker);
    assert!(
        report["memo_hits"].as_u64().unwrap_or_default() >= 3,
        "{report}"
    );
    let object = point(&fixture, "User\nlocal a")
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None,
        )
        .unwrap();
    assert_eq!(
        object["uri"],
        file_uri(&fixture.root.join(PROVIDER)),
        "{object}"
    );
    let line = ACTORS[..ACTORS.find("s.User=tq.dimension{key=tq.Integer}").unwrap()]
        .matches('\n')
        .count();
    assert_eq!(object["range"]["start"]["line"], line, "{object}");
}

#[test]
fn built_access_rejects_mixed_member_and_non_member_executions() {
    let source = r#"local s=tq.namespace('mixed')
tq.use(s)
s.Item=tq.dimension{key=tq.Integer}
s.code=tq.dimension{key=tq.Integer}
s.Item:with_namespace(s):declare('code',tq.Integer)
local function pick(u) return u.code end
local metric=pick(s.Item)
"#;
    let fixture = Fixture::new();
    let path = fixture.root.join(FILE);
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    check(
        &fixture,
        &mut worker,
        "code end",
        "mixed.code",
        "Integer",
        (FILE, "s.Item:with_namespace"),
    );
    for other in ["pick(s)", "pick({code=42})"] {
        fs::write(&path, format!("{source}local other={other}\n")).unwrap();
        publish_saved_change(&worker, &path).unwrap();
        for op in [EditorOperation::Hover, EditorOperation::Definition] {
            let answer = point(&fixture, "code end")
                .evaluate(&mut worker, &fixture.root, op, None)
                .unwrap();
            assert!(answer.is_null(), "{other}: {answer}");
        }
    }
    fs::write(&path, source).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    check(
        &fixture,
        &mut worker,
        "code end",
        "mixed.code",
        "Integer",
        (FILE, "s.Item:with_namespace"),
    );
}

#[test]
fn built_access_keeps_mixed_evidence_on_exported_call_memo_hits() {
    let provider = r#"local s=tq.namespace('mixed')
tq.use(s)
s.Item=tq.dimension{key=tq.Integer}
s.code=tq.dimension{key=tq.Integer}
s.Item:with_namespace(s):declare('code',tq.Integer)
s.probe=function(kind)
  local ns=tq.namespace('mixed')
  local u=ns
  if kind=='metric' then u=ns.Item end
  local value=u.code
  return true
end
"#;
    let fixture = Fixture::new();
    fs::write(fixture.root.join(FILE), provider).unwrap();
    let path = fixture.root.join("caller.lua");
    let single = "local s=tq.namespace('mixed')\nlocal a=s.probe('metric')\n";
    let both = format!("{single}local b=s.probe('object')\n");
    fs::write(&path, single).unwrap();
    let mut worker = fixture.worker();
    let check_single = |worker: &mut Worker| {
        check(
            &fixture,
            worker,
            "code\n  return",
            "mixed.code",
            "Integer",
            (FILE, "s.Item:with_namespace"),
        );
    };
    check_single(&mut worker);
    for (index, extra) in ["", "local unrelated=1\n"].into_iter().enumerate() {
        fs::write(&path, format!("{both}{extra}")).unwrap();
        let report = rebuild_access(&worker, &path);
        let answer = point(&fixture, "code\n  return")
            .evaluate(
                &mut worker,
                &fixture.root,
                EditorOperation::Definition,
                None,
            )
            .unwrap();
        assert!(answer.is_null(), "{answer}");
        if index == 1 {
            assert!(
                report["memo_hits"].as_u64().unwrap_or_default() >= 2,
                "{report}"
            );
        }
    }
    fs::write(&path, single).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    check_single(&mut worker);
}

#[test]
fn built_access_preserves_the_alias_of_a_shared_cell_after_reselection() {
    const PROVIDER: &str = "schema.lua";
    let source = r#"local s=tq.namespace('shop')
local a=tq.namespace('alpha')
local b=tq.namespace('beta')
s.User=tq.dimension{key=tq.Integer}
s.User:with_namespace(s):declare('raw',tq.Integer)
local computed=s.User:with_namespace(s).raw
s.User:with_namespace(b).amount=computed
s.User:with_namespace(a).price=computed
"#;
    let consumer = r#"local shop=tq.namespace('shop')
tq.use('beta',{rename={amount='price'}})
tq.use('alpha')
local function value(d) return d.price end
local result=value(shop.User)
"#;
    let fixture = Fixture::new();
    let provider = fixture.root.join(PROVIDER);
    fs::write(&provider, source).unwrap();
    fs::write(fixture.root.join(FILE), consumer).unwrap();
    let mut worker = fixture.worker();
    check(
        &fixture,
        &mut worker,
        "price end",
        "alpha.price",
        "Integer",
        (PROVIDER, "price=computed"),
    );
    let published = worker.runtime.as_ref().unwrap().host.published().unwrap();
    let selected = |namespace: &str, name: &str| {
        let Inspection::Names(names) = published
            .inspect(InspectTarget::Namespace {
                namespace: namespace.into(),
                name: None,
            })
            .unwrap()
        else {
            panic!("missing metric")
        };
        let candidates = names
            .into_iter()
            .filter(|(key, _)| key.split('\0').next() == Some(name))
            .flat_map(|(_, values)| values)
            .collect::<Vec<_>>();
        assert_eq!(candidates.len(), 1);
        candidates[0].cell.clone()
    };
    assert_eq!(selected("alpha", "price"), selected("beta", "amount"));
    let count = fixture.builds();
    let removed = source.replace("s.User:with_namespace(a).price=computed", "");
    fs::write(&provider, &removed).unwrap();
    publish_saved_change(&worker, &provider).unwrap();
    let beta = (PROVIDER, "amount=computed");
    check(
        &fixture,
        &mut worker,
        "price end",
        "beta.amount",
        "Integer",
        beta,
    );
    assert_eq!(
        fixture.builds(),
        count,
        "a Name change replayed the consumer"
    );
    let cold = Fixture::new();
    fs::write(cold.root.join(PROVIDER), removed).unwrap();
    fs::write(cold.root.join(FILE), consumer).unwrap();
    check(
        &cold,
        &mut cold.worker(),
        "price end",
        "beta.amount",
        "Integer",
        beta,
    );
    fs::write(&provider, source).unwrap();
    publish_saved_change(&worker, &provider).unwrap();
    check(
        &fixture,
        &mut worker,
        "price end",
        "alpha.price",
        "Integer",
        (PROVIDER, "price=computed"),
    );
}
