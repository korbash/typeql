//! A reference declared on a selection keeps that selection on every read
//! path: when the model is built, after a reopen and in the saved hash.
use super::{append_fixture, reference, Result};
use crate::{
    module_graph::identity_tests::proven_fixture,
    semantic_plan::{domains::Domain, identity::BuiltinKind, values::{StaticType, Value}, Type},
    storage::{CellId, CellInput, CellNameKey},
    Engine, Transaction,
};
use serde_json::{json, Value as Json};

fn at(name: &str) -> String {
    format!("@typeql:{name}")
}
fn arg(name: &str) -> Json {
    json!({"reference":at(name)})
}
fn table(entries: Json) -> Json {
    json!({"kind":"table","entries":entries})
}
fn root(name: &str) -> Json {
    json!({"kind":"dimension","ref":at(name),"name":name,"arguments":1,
        "options":table(json!({"s:key":{"dimension":"integer"}}))})
}
fn field(name: &str, domain: &str, returns: Json) -> Json {
    json!({"kind":"field","ref":at(name),"domain":at(domain),"name":name,"returns":returns})
}
fn call(name: &str, callee: &str, method: &str, arguments: Json) -> Json {
    json!({"kind":"call","ref":at(name),"callee":at(callee),"method":method,"arguments":arguments})
}
fn sdk(name: &str, operator: &str, mut fields: Json) -> Json {
    fields["kind"] = json!("sdk");
    fields["name"] = json!(operator);
    fields["ref"] = json!(at(name));
    fields
}
/// `receiver.member`
fn read(name: &str, receiver: &str, member: &str) -> Json {
    json!({"kind":"member","ref":at(name),"receiver":at(receiver),"name":member,
        "scope":{"namespace":"fixture"}})
}
/// `domain.name = body`
fn publish(name: &str, domain: &str, body: &str) -> Json {
    json!({"kind":"formula","ref":at(&format!("{name}:published")),"name":name,"qualified":true,
        "domain":{"$typeql_name":CellNameKey::object("fixture", domain)},
        "formula":{"reference":at(body)}})
}
/// `fixture.name = receiver:filter(field:eq(value))`
fn selection(name: &str, field: &str, value: Json) -> Vec<Json> {
    let test = format!("{name}:test");
    vec![
        call(&test, field, "eq", json!([{"value":value}])),
        call(name, "User", "filter", json!([arg(&test)])),
        export(name),
    ]
}
fn export(name: &str) -> Json {
    json!({"kind":"export","ref":at(&format!("{name}:object")),"namespace":at("fixture"),
        "name":name,"value":at(name),"location":{"path":"model.lua","line":1}})
}

/// `Selected` and `Other` are two selections of `User` with one static bound.
/// `tax` is declared only on the first, `vat` only on the second.
fn model(country: &str) -> Vec<Json> {
    let mut records = vec![
        json!({"kind":"namespace","ref":at("fixture"),"name":"fixture"}),
        json!({"kind":"default_namespace","ref":at("default"),"path":"model.lua","top_level":true,
            "namespace":at("fixture")}),
        root("User"),
        export("User"),
        root("Deal"),
        export("Deal"),
        field("country", "User", json!("string")),
        field("level", "User", json!("integer")),
        json!({"kind":"field","ref":at("code"),"domain":at("User"),"name":"code","returns":"integer",
            "options":table(json!({"s:inverse":{"value":true}}))}),
    ];
    records.extend(selection("Selected", "country", json!(country)));
    records.extend(selection("Other", "country", json!("IT")));
    records.extend([
        publish("tax", "Selected", "level"),
        publish("vat", "Other", "level"),
        sdk("Selected|null", "set_operation", json!({"operator":"public_union",
            "left":{"dimension":at("Selected")},"right":{"dimension":"null"}})),
        field("serial", "Deal", json!("integer")),
        field("buyer", "Deal", json!(at("User"))),
        field("partner", "Deal", json!(at("Selected"))),
        field("helper", "Deal", json!(at("Selected|null"))),
        // Two chained publications of each reference.
        read("buyer.0", "Deal", "buyer"),
        read("partner.0", "Deal", "partner"),
        publish("partner_1", "Deal", "partner.0"),
        read("partner.1", "Deal", "partner_1"),
        publish("partner_2", "Deal", "partner.1"),
        read("partner.2", "Deal", "partner_2"),
        read("helper.0", "Deal", "helper"),
        publish("helper_1", "Deal", "helper.0"),
        read("helper.1", "Deal", "helper_1"),
        publish("helper_2", "Deal", "helper.1"),
        read("helper.2", "Deal", "helper_2"),
        publish("partner_tax", "Deal", "partner.2:tax"),
        publish("helper_tax", "Deal", "helper.2:tax"),
    ]);
    let publication = records.len() - 2;
    records.splice(
        publication..publication,
        [read("partner.2:tax", "partner.2", "tax"), read("helper.2:tax", "helper.2", "tax")],
    );
    records
}

fn declare(engine: &Engine, module: &str, records: Vec<Json>) -> Result<()> {
    let records = records.into_iter().map(|mut record| {
        record["location"] = json!({"path":format!("{module}.lua"),"line":1});
        record
    });
    engine.saved_name_scope(module, false, true)?;
    append_fixture(engine, proven_fixture(json!({
        "builtins":[
            {"input":"number","name":"Number"},{"input":"integer","name":"Integer"},
            {"input":"boolean","name":"Bool"},{"input":"null","name":"Null"},
            {"input":"string","name":"String"},{"input":{"$typeql_builtin":"Unit"},"name":"Unit"},
            {"input":"time","name":"Time"},{"input":"duration","name":"Duration"},
            {"input":"calendar","name":"CalendarDuration"},{"input":"record","name":"Record"}
        ],
        "records":records.collect::<Vec<_>>()
    })))?;
    engine.save_module_return(crate::lua_boundary::ModuleSave {
        name: module.into(),
        path: format!("{module}.lua"),
        output: crate::lua_boundary::LuaValue::Literal(crate::datum::Datum::Boolean(true)),
        callables: Default::default(),
        conservative: Vec::new(),
    })?;
    engine.saved_name_scope_finish(module, false)
}

fn save(engine: &mut Engine, module: &str, records: Vec<Json>) -> Result<()> {
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin(module)?;
    declare(engine, module, records)?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)
}

fn object(name: &str) -> Result<CellId> {
    let store = &crate::context::current().store;
    Ok(store.cell_name("fixture", name)?.expect("a published object").cell)
}
/// The formula cell published as `domain.name`.
fn metric(domain: &str, name: &str) -> Result<CellId> {
    let store = &crate::context::current().store;
    let domain = store.cell_dimension_domain(&object(domain)?)?.expect("a dimension").key()?;
    let key = CellNameKey::metric("fixture", name, domain);
    Ok(store.cell_get_name(&key)?.unwrap_or_else(|| panic!("{name} is not published")).cell)
}
fn body(published: CellId) -> Result<CellId> {
    let cell = crate::context::current().store.require_cell(&published)?;
    let Some(CellInput::Cell(body)) = cell.formula.inputs.get(1) else {
        panic!("a formula has a body")
    };
    Ok(*body)
}
fn hash(cell: CellId) -> Result<String> {
    Ok(crate::context::current().store.require_cell(&cell)?.type_hash.get().unwrap().hex())
}
fn nullable(cell: CellId) -> Result<bool> {
    let StaticType::Metric(dtype) = &crate::context::current().store.require_cell(&cell)?.result.r#type
    else {
        panic!("a metric")
    };
    Ok(!dtype.result.disjoint(&Type::builtin(BuiltinKind::Null))?)
}
/// The exact present values, when the analysis knows them.
fn values(cell: CellId) -> Result<Option<Domain>> {
    Domain::values_cell(&cell, &mut crate::context::current().store.fetch())
}

/// The saved hash is what the analysis derives again from the saved inputs.
fn derived_hash(cell: CellId) -> Result<String> {
    let store = &crate::context::current().store;
    Ok(Domain::signature_id(&store.require_cell(&cell)?, &mut store.fetch())?.hex())
}

/// A store file that is removed with the test.
struct Saved(std::path::PathBuf);
impl Saved {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir()
            .join(format!("typeql-relative-types-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn open(&self) -> Result<Engine> {
        Engine::open(self.0.join("model.redb"))
    }
}
impl Drop for Saved {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_reference_is_one_exact_set_through_publications_and_a_reopen() -> Result<()> {
    let check = || -> Result<Vec<String>> {
        let store = &crate::context::current().store;
        let mut fetch = store.fetch();
        let set = |name| -> Result<Domain> {
            Ok(Domain::dimension_cell(&object(name)?, &mut fetch)?.expect("a dimension"))
        };
        let [user, selected, other, deal] = {
            let mut set = set;
            [set("User")?, set("Selected")?, set("Other")?, set("Deal")?]
        };
        // One static bound, different sets.
        assert_eq!(selected.upper(), user.upper());
        assert_eq!(other.upper(), user.upper());
        assert!(!selected.covers(&user)? && selected.disjoint(&other)?);
        let mut hashes = vec![hash(object("Selected")?)?, hash(object("Other")?)?];
        for (name, optional) in [("partner", false), ("helper", true)] {
            // The declaration, both publications and the reads between them.
            let first = metric("Deal", &format!("{name}_1"))?;
            let second = metric("Deal", &format!("{name}_2"))?;
            let forms = [metric("Deal", name)?, first, second, body(first)?, body(second)?];
            for cell in forms {
                assert_eq!(nullable(cell)?, optional, "{name}");
                let values = values(cell)?.expect("a declared set");
                assert!(values.equivalent(&selected)?, "{name}");
                assert!(values.disjoint(&other)?, "{name}");
                assert_eq!(derived_hash(cell)?, hash(cell)?, "{name}");
                let domain = Domain::metric_cell(&cell, &mut store.fetch())?.unwrap();
                assert!(domain.equivalent(&deal)?, "{name}");
            }
            assert_eq!(
                forms.map(|cell| hash(cell).unwrap()),
                std::array::from_fn(|_| hash(forms[0]).unwrap()),
                "{name}: a local and an imported type have one hash"
            );
            let tax = metric("Deal", &format!("{name}_tax"))?;
            assert_eq!(nullable(tax)?, optional, "tax is defined on every {name}");
            hashes.extend([hash(forms[0])?, hash(tax)?]);
        }
        // A plain reference has the same bound and another exact type.
        assert_ne!(hash(metric("Deal", "buyer")?)?, hash(metric("Deal", "partner")?)?);
        Ok(hashes)
    };
    let saved = Saved::new("chain");
    let mut engine = saved.open()?;
    save(&mut engine, "model", model("DE"))?;
    let built = engine.with(check)?;
    drop(engine);
    assert_eq!(saved.open()?.with(check)?, built);
    Ok(())
}

/// Who may read a metric of a selection: `x.vat` on a value of `Selected`.
fn error_of(records: Vec<Json>, name: &str) -> Result<Option<String>> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    append_fixture(&engine, proven_fixture(json!({"records":[]})))?;
    let mut all = model("DE");
    all.extend(records);
    declare(&engine, "model", all)?;
    engine.with(|| {
        let context = crate::context::current();
        let cell = reference(&context.module_graph.borrow(), &json!(at(name)))?;
        Ok(match &context.store.require_cell(&cell)?.result.value {
            Value::Error(error) => Some(error.message.clone()),
            _ => None,
        })
    })
}

/// A history with one live branch, whose `person` is in `Selected`.
fn history(reader: Json) -> Vec<Json> {
    let mut records = vec![
        sdk("Event:family", "history_family", json!({"namespace":at("fixture"),"object":"Event",
            "argument_count":1,"options":table(json!({
                "s:id":{"dimension":"integer"},"s:revision":{"dimension":"integer"}}))})),
        sdk("Event:v1", "history_branch", json!({"family":at("Event:family"),"label":{"value":1},
            "argument_count":1})),
        sdk("Event:deleted", "history_branch", json!({"family":at("Event:family"),
            "label":{"value":"deleted"},"argument_count":1})),
        field("person", "Event:v1", json!(at("Selected"))),
        sdk("Event:states", "one_of", json!({"alternatives":table(json!({
            "n:1":{"reference":at("Event:v1")},"n:2":{"reference":at("Event:deleted")}}))})),
        sdk("Event:current", "current", json!({"receiver":at("Event:states"),"argument_count":0})),
    ];
    for (name, value) in
        [("EventState", "Event:v1"), ("Event", "Event:states"), ("EventNow", "Event:current")]
    {
        let mut object = export(name);
        object["value"] = json!(at(value));
        records.push(object);
    }
    records.push(reader);
    records
}

/// Every way to obtain a value of a reference: records that define `x`, the
/// set it is published on, and whether the operation establishes its exact set.
fn operations(country: &str) -> Vec<(&'static str, Vec<Json>, &'static str, bool)> {
    let ordered = |by: &str| json!([table(json!({"s:by":arg(by),"s:order_by":arg("serial")}))]);
    let positive = call("positive", "serial", "gt", json!([{"value":0}]));
    let pair = |name: &str| sdk(name, "tuple", json!({"values":[arg("partner.0"),arg("serial")]}));
    let named = |name: &str| {
        sdk(name, "tuple", json!({"values":[table(json!({"s:who":arg("partner.0"),"s:n":arg("serial")}))]}))
    };
    let first_role = |tuple: &str| sdk("x", "position", json!({"receiver":at(tuple),"index":1}));
    let mut operations = vec![
        ("property", vec![read("x", "Deal", "partner")], "Deal", true),
        ("nullable property", vec![read("x", "Deal", "helper")], "Deal", true),
        ("publication", vec![read("x", "Deal", "partner_2")], "Deal", true),
        ("read on a filter", vec![
            positive.clone(),
            call("Part", "Deal", "filter", json!([arg("positive")])),
            export("Part"),
            read("x", "Part", "partner"),
        ], "Part", true),
        ("at", vec![call("x", "partner.0", "at", json!([arg("Deal")]))], "Deal", true),
        ("path", vec![
            field("previous", "Deal", json!(at("Deal"))),
            read("previous.0", "Deal", "previous"),
            read("x", "previous.0", "partner_2"),
        ], "Deal", true),
        ("lag", vec![call("x", "partner.0", "lag", json!([table(json!({"s:order_by":arg("serial")}))]))], "Deal", true),
        ("first", vec![call("x", "partner.0", "first", ordered("buyer"))], "User", true),
        ("first fact", vec![
            read("rank", "Selected", "level"),
            call("x", "Selected", "first", json!([table(json!({"s:by":arg("rank"),"s:order_by":arg("rank")}))])),
        ], "", true),
        ("asof", vec![
            call("latest", "partner.0", "first", ordered("serial")),
            call("x", "latest", "asof", json!([arg("serial")])),
        ], "Deal", true),
        ("inverse", vec![
            read("code.0", "Selected", "code"),
            call("x", "code.0", "inverse", json!([arg("serial")])),
        ], "Deal", true),
        ("as_type of the selection", vec![call("x", "partner.0", "as_type", json!([{"dimension":at("Selected")}]))], "Deal", true),
        ("as_type of the base", vec![call("x", "partner.0", "as_type", json!([{"dimension":at("User")}]))], "Deal", false),
        ("with_inverse", vec![
            call("back", "partner.0", "inverse_value", json!([])),
            call("x", "partner.0", "with_inverse", json!([arg("back")])),
        ], "Deal", true),
        ("inverse_value", vec![call("x", "partner.0", "inverse_value", json!([]))], "", true),
        ("top", vec![call("x", "partner.0", "top", json!([table(json!({"s:by":arg("serial")}))]))], "Deal", true),
        ("tuple position", vec![pair("pair"), first_role("pair")], "Deal", true),
        ("tuple role", vec![named("pair"), read("x", "pair", "who")], "Deal", true),
        ("published tuple role", vec![
            named("pair"),
            publish("pair", "Deal", "pair"),
            read("pair.0", "Deal", "pair"),
            read("x", "pair.0", "who"),
        ], "Deal", true),
        ("nested tuple role", vec![
            named("pair"),
            sdk("outer", "tuple", json!({"values":[arg("pair"),arg("serial")]})),
            sdk("inner", "position", json!({"receiver":at("outer"),"index":1})),
            read("x", "inner", "who"),
        ], "Deal", true),
        ("image role", vec![
            pair("pair"),
            sdk("Pairs", "image", json!({"value":at("pair"),"argument_count":1,
                "names":table(json!({"n:1":{"value":"who"},"n:2":{"value":"n"}}))})),
            // A role of a local image is its own field, not a published one.
            json!({"kind":"member","ref":at("x"),"receiver":at("Pairs"),"name":"who"}),
        ], "", true),
        ("role of a reference to an image", vec![
            pair("pair"),
            sdk("Pairs", "image", json!({"value":at("pair"),"argument_count":1,
                "names":table(json!({"n:1":{"value":"who"},"n:2":{"value":"n"}}))})),
            export("Pairs"),
            field("kind", "Deal", json!(at("Pairs"))),
            read("kind.0", "Deal", "kind"),
            sdk("x", "position", json!({"receiver":at("kind.0"),"index":1})),
        ], "Deal", true),
        ("field of one history branch", history(read("x", "Event:v1", "person")), "EventState", true),
        // Several sources: the common type of the branches is the base.
        ("field of a history", history(read("x", "Event:states", "person")), "Event", false),
        ("field of current", history(read("x", "Event:current", "person")), "EventNow", false),
        ("top with another reference", vec![
            call("x", "partner.0", "top", json!([table(json!({"s:by":arg("serial"),"s:other":arg("buyer")}))])),
        ], "Deal", false),
        ("a name on two branches", vec![
            field("boss", "User", json!(at("Selected"))),
            read("boss.1", "Selected", "boss"),
            read("boss.2", "Other", "boss"),
            publish("mate", "Selected", "boss.1"),
            {
                let mut second = publish("mate", "Other", "boss.2");
                second["ref"] = json!(at("mate:other"));
                second
            },
            read("x", "buyer.0", "mate"),
        ], "Deal", false),
    ];
    operations.extend(choices(country).into_iter().map(|(name, records, exact, _)| (name, records, "Deal", exact)));
    operations
}

/// Ways to choose a value between several references: records that define
/// `x` on `Deal`, whether it keeps the selection, and whether it can be null.
fn choices(country: &str) -> Vec<(&'static str, Vec<Json>, bool, bool)> {
    let coalesce = |first: &str, rest: &[&str]| {
        vec![call("x", first, "coalesce", rest.iter().map(|name| arg(name)).collect())]
    };
    let choose = |when: &str, yes: &str, no: &str| {
        vec![call("x", when, "choose", json!([arg(yes), arg(no)]))]
    };
    let case = |name: &str, when: &str, value: &str, default: Option<&str>| {
        let mut entries = json!({"n:1":table(json!({"n:1":arg(when),"n:2":arg(value)}))});
        if let Some(default) = default {
            entries["s:default"] = arg(default);
        }
        vec![call(name, "Deal", "case", json!([table(entries)]))]
    };
    let positive = || vec![call("positive", "serial", "gt", json!([{"value":0}]))];
    // Every serial is an integer.
    let always = || vec![call("always", "serial", "is", json!([{"dimension":"integer"}]))];
    let absent = || vec![call("absent", "helper.0", "is", json!([{"value":null}]))];
    let flag = || vec![
        sdk("bool|null", "set_operation", json!({"operator":"public_union",
            "left":{"dimension":"boolean"},"right":{"dimension":"null"}})),
        field("flag", "Deal", json!(at("bool|null"))),
        read("flag.0", "Deal", "flag"),
    ];
    // `Deal.other` refers to a user selected in another way.
    let reference = |selected: Vec<Json>, set: &str| {
        [selected, vec![field("other", "Deal", json!(at(set))), read("other.0", "Deal", "other")]].concat()
    };
    let other = || reference(vec![], "Other");
    let senior = || reference(selection("Senior", "level", json!(7)), "Senior");
    let again = || reference(selection("Again", "country", json!(country)), "Again");
    vec![
        ("coalesce", coalesce("helper.0", &["partner.0"]), true, false),
        ("coalesce of publications", coalesce("helper.2", &["partner.1"]), true, false),
        ("coalesce of nullable values", coalesce("helper.0", &["helper.2"]), true, true),
        ("case", [positive(), case("x", "positive", "partner.0", Some("helper.0"))].concat(), true, true),
        ("case of one value", [positive(), case("x", "positive", "partner.0", Some("partner.0"))].concat(), true, false),
        ("case without a default", [positive(), case("x", "positive", "partner.0", None)].concat(), true, true),
        ("case where the default is present",
            [absent(), case("x", "absent", "partner.0", Some("helper.0"))].concat(), true, false),
        ("choose", [positive(), choose("positive", "partner.0", "helper.0")].concat(), true, true),
        ("choose of one value", [positive(), choose("positive", "partner.0", "partner.0")].concat(), true, false),
        ("choose on a nullable condition", [flag(), choose("flag.0", "partner.0", "partner.0")].concat(), true, true),
        ("nested choices", [
            positive(),
            case("inner", "positive", "partner.0", None),
            coalesce("inner", &["helper.0", "partner.2"]),
        ].concat(), true, false),
        ("the same selection under another name",
            [again(), coalesce("helper.0", &["other.0"])].concat(), true, false),
        // The other selection is never reached.
        ("an operand after a required one", [other(), coalesce("partner.0", &["other.0"])].concat(), true, false),
        ("a third operand after a required one",
            [other(), coalesce("helper.0", &["partner.0", "other.0"])].concat(), true, false),
        ("a default after a certain branch",
            [other(), always(), case("x", "always", "partner.0", Some("other.0"))].concat(), true, false),
        ("the second arm of a certain condition",
            [other(), always(), choose("always", "partner.0", "other.0")].concat(), true, false),
        // One static bound, different selections.
        ("coalesce that ends in the other selection",
            [other(), coalesce("helper.0", &["helper.2", "other.0"])].concat(), false, false),
        ("case with the other selection",
            [other(), positive(), case("x", "positive", "partner.0", Some("other.0"))].concat(), false, false),
        ("choose with the other selection",
            [other(), positive(), choose("positive", "other.0", "partner.0")].concat(), false, false),
        ("choose with the base", [positive(), choose("positive", "partner.0", "buyer.0")].concat(), false, false),
        ("coalesce with an overlapping selection",
            [senior(), coalesce("helper.0", &["other.0"])].concat(), false, false),
        ("choose with an overlapping selection",
            [senior(), positive(), choose("positive", "partner.0", "other.0")].concat(), false, false),
    ]
}

/// A choice between values of one selection is a value of it, and nothing
/// but the operation makes it null (semantics §3.2, completeness).
#[test]
fn a_choice_between_values_of_one_selection_keeps_it() -> Result<()> {
    let mut wrong = Vec::new();
    for (index, (name, _, exact, optional)) in choices("DE").into_iter().enumerate() {
        let build = |country: &str| -> Result<_> {
            let saved = Saved::new("choices");
            let mut engine = saved.open()?;
            let mut records = model(country);
            records.extend(choices(country).swap_remove(index).1);
            records.extend([
                publish("x_1", "Deal", "x"),
                read("x.1", "Deal", "x_1"),
                publish("x_2", "Deal", "x.1"),
                read("x.2", "Deal", "x_2"),
                read("x.2:tax", "x.2", "tax"),
                publish("x_tax", "Deal", "x.2:tax"),
            ]);
            save(&mut engine, "model", records)?;
            let check = || -> Result<_> {
                let store = &crate::context::current().store;
                let selected = values(object("Selected")?)?.unwrap();
                let (first, second) = (metric("Deal", "x_1")?, metric("Deal", "x_2")?);
                let tax = metric("Deal", "x_tax")?;
                let mut found = Vec::new();
                for cell in [body(first)?, first, body(second)?, second] {
                    let kept = match values(cell)? {
                        Some(values) => values.equivalent(&selected)?,
                        None => false,
                    };
                    assert_eq!(derived_hash(cell)?, hash(cell)?, "{name}");
                    found.push((kept, nullable(cell)?, hash(cell)?, store.result_row(&cell)?));
                }
                let StaticType::Metric(dtype) = &store.require_cell(&tax)?.result.r#type else {
                    panic!("a metric")
                };
                let number = Type::builtin(BuiltinKind::Number);
                let present = dtype.result.without_null(&Type::builtin(BuiltinKind::Null))?;
                assert!(present.subtype(&number)?, "{name}: {:?}", dtype.result);
                Ok((found, nullable(tax)?, store.result_row(&tax)?))
            };
            let built = engine.with(check)?;
            // A reader of the value and of its selection changes no saved row.
            let named = |mut record: Json, key: &str| {
                record[key] = json!({"$typeql_name":CellNameKey::object("fixture", "Deal")});
                record
            };
            save(&mut engine, "reader", vec![
                named(read("x", "", "x_2"), "receiver"),
                read("seen", "x", "level"),
                publish("seen", "Deal", "seen"),
            ])?;
            assert_eq!(engine.with(check)?, built, "{name}: a reader changes the value");
            drop(engine);
            assert_eq!(saved.open()?.with(check)?, built, "{name}: another value after a reopen");
            Ok(built)
        };
        let [german, french] = [build("DE")?, build("FR")?];
        for (country, (cells, tax, _)) in [("DE", &german), ("FR", &french)] {
            for (kept, nullable, _, _) in cells {
                if (*kept, *nullable) != (exact, optional) {
                    wrong.push(format!("{name}, {country}: keeps {kept}, null {nullable}"));
                }
            }
            if *tax != (optional || !exact) {
                wrong.push(format!("{name}, {country}: tax is null: {tax}"));
            }
        }
        let hashes = |cells: &[(bool, bool, String, Vec<u8>)]| {
            cells.iter().map(|cell| cell.2.clone()).collect::<std::collections::BTreeSet<_>>()
        };
        let (german, french) = (hashes(&german.0), hashes(&french.0));
        if german.len() != 1 || french.len() != 1 || (german != french) != exact {
            wrong.push(format!("{name}: hashes {german:?} and {french:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The analysis and the saved hash follow one rule: an operation either keeps
/// the selection in both or widens to the base in both.
#[test]
fn every_operation_keeps_or_widens_the_selection_in_the_analysis_and_the_hash() -> Result<()> {
    let mut wrong = Vec::new();
    for (index, (name, records, domain, exact)) in operations("DE").into_iter().enumerate() {
        let mut hashes = Vec::new();
        for country in ["DE", "FR"] {
            let saved = Saved::new("operations");
            let mut engine = saved.open()?;
            let mut all = model(country);
            all.extend(operations(country).swap_remove(index).1);
            all.push(read("x.tax", "x", "tax"));
            if !domain.is_empty() {
                all.extend([publish("x", domain, "x"), publish("x_tax", domain, "x.tax")]);
            }
            engine.command(Transaction::Begin)?;
            engine.saved_names_begin("model")?;
            declare(&engine, "model", all)?;
            hashes.push(engine.with(|| -> Result<_> {
                let context = crate::context::current();
                let find = |name: &str| reference(&context.module_graph.borrow(), &json!(at(name)));
                let x = find("x")?;
                if let Value::Error(error) = &context.store.require_cell(&x)?.result.value {
                    wrong.push(format!("{name}, {country}: {}", error.message));
                    return Ok(String::new());
                }
                let selected = values(find("partner.0")?)?.unwrap();
                let kept = match values(x)? {
                    Some(values) => selected.equivalent(&values)?,
                    None => false,
                };
                if kept != exact {
                    wrong.push(format!("{name}, {country}: the analysis keeps the selection: {kept}"));
                }
                // Null comes from the operation itself, or from a base value
                // outside the selection.
                if nullable(find("x.tax")?)? != (nullable(x)? || !exact) {
                    wrong.push(format!("{name}, {country}: tax is null on {exact} values"));
                }
                hash(x)
            })?);
            engine.saved_names_finish()?;
            if let Err(error) = engine.validate_declarations() {
                wrong.push(format!("{name}, {country}: {error}"));
            }
            engine.command(Transaction::Commit)?;
            drop(engine);
            if domain.is_empty() {
                continue;
            }
            // Nothing derived while building survives the reopen.
            saved.open()?.with(|| -> Result<_> {
                let x = metric(domain, "x")?;
                let selected = Domain::dimension_cell(
                    &object("Selected")?,
                    &mut crate::context::current().store.fetch(),
                )?;
                let kept = match (values(x)?, selected) {
                    (Some(values), Some(selected)) => selected.equivalent(&values)?,
                    _ => false,
                };
                if kept != exact || derived_hash(x)? != hash(x)? {
                    wrong.push(format!("{name}, {country}: another type after a reopen"));
                }
                Ok(())
            })?;
        }
        if (hashes[0] != hashes[1]) != exact {
            wrong.push(format!("{name}: the hash keeps the selection: {}", !exact));
        }
        let mut foreign = records;
        foreign.push(read("x.vat", "x", "vat"));
        let error = error_of(foreign, "x.vat")?;
        if error.as_ref().is_some_and(|error| error.contains("not applicable")) != exact {
            wrong.push(format!("{name}: a metric of the other selection: {error:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The keys of `by` are the domain of an aggregate (semantics §6.2): in the
/// analysis of the bare aggregate, in its hash and in its publication.
#[test]
fn an_aggregate_by_a_reference_is_declared_on_its_exact_set() -> Result<()> {
    const DOMAINS: [(&str, &str, &str); 6] = [
        ("by_partner", "Selected", "Other"),
        ("by_helper", "Selected", "Other"),
        ("by_pair", "SelectedSlot", "OtherSlot"),
        ("by_named", "SelectedNamed", "OtherNamed"),
        ("by_optional", "OptionalSlot", "OtherSlot"),
        ("by_buyer", "User", "Deal"),
    ];
    let hashes = |country: &str| -> Result<_> {
        let mut engine = Engine::memory()?;
        let mut records = model(country);
        let sum = |name: &str, by: &str| {
            call(name, "serial", "sum", json!([table(json!({"s:by":arg(by)}))]))
        };
        let slot = |name: &str, person: &str| {
            sdk(name, "set_operation", json!({"operator":"product",
                "left":{"dimension":at(person)},"right":{"dimension":"integer"}}))
        };
        let named = |name: &str, person: &str| {
            sdk(name, "named_product", json!({"fields":table(json!({
                "s:who":{"dimension":at(person)},"s:n":{"dimension":"integer"}}))}))
        };
        records.extend([
            slot("SelectedSlot", "Selected"), export("SelectedSlot"),
            slot("OtherSlot", "Other"), export("OtherSlot"),
            slot("OptionalSlot", "Selected|null"), export("OptionalSlot"),
            named("SelectedNamed", "Selected"), export("SelectedNamed"),
            named("OtherNamed", "Other"), export("OtherNamed"),
            sdk("pair", "tuple", json!({"values":[arg("partner.2"),arg("serial")]})),
            sdk("optional", "tuple", json!({"values":[arg("helper.2"),arg("serial")]})),
            sdk("named", "tuple", json!({"values":[
                table(json!({"s:who":arg("partner.2"),"s:n":arg("serial")}))]})),
            sum("by_partner", "partner.2"),
            sum("by_helper", "helper.2"),
            sum("by_pair", "pair"),
            sum("by_named", "named"),
            sum("by_optional", "optional"),
            sum("by_buyer", "buyer"),
        ]);
        records.extend(DOMAINS.map(|(name, domain, _)| publish(name, domain, name)));
        save(&mut engine, "model", records)?;
        engine.with(|| {
            let mut wrong = Vec::new();
            let mut hashes = Vec::new();
            for (name, domain, foreign) in DOMAINS {
                let published = metric(domain, name)?;
                let bare = body(published)?;
                let context = crate::context::current();
                let mut fetch = context.store.fetch();
                let analysed = Domain::metric_cell(&bare, &mut fetch)?.unwrap();
                let foreign = Domain::dimension_cell(&object(foreign)?, &mut fetch)?.unwrap();
                if !analysed.disjoint(&foreign)? || !foreign.disjoint(&analysed)? {
                    wrong.push(format!("{name}: the analysis forgets the key"));
                }
                if hash(published)? != hash(bare)? {
                    wrong.push(format!("{name}: the publication has another hash"));
                }
                hashes.push(hash(bare)?);
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
            Ok(hashes)
        })
    };
    let (german, french) = (hashes("DE")?, hashes("FR")?);
    for (index, (name, ..)) in DOMAINS.into_iter().enumerate() {
        assert_eq!(german[index] != french[index], name != "by_buyer", "{name}");
    }
    // Null is no group, so the optional key has the same domain. In a tuple
    // it is a component of a present key.
    assert_eq!(german[0], german[1]);
    assert_ne!(german[2], german[4]);
    Ok(())
}

/// The extremum of a selection of numbers is one of them.
#[test]
fn min_and_max_return_a_value_of_the_same_selection() -> Result<()> {
    let hashes = |country: &str| -> Result<_> {
        let mut engine = Engine::memory()?;
        let mut records = model(country);
        records.extend([
            read("level.0", "Selected", "level"),
            sdk("Levels", "image", json!({"value":at("level.0"),"argument_count":0})),
            export("Levels"),
            field("grade", "Deal", json!(at("Levels"))),
            read("grade.0", "Deal", "grade"),
        ]);
        for name in ["min", "max"] {
            records.extend([
                call(name, "grade.0", name, json!([table(json!({"s:by":arg("buyer")}))])),
                publish(name, "User", name),
            ]);
        }
        save(&mut engine, "model", records)?;
        engine.with(|| {
            let levels = values(object("Levels")?)?.unwrap();
            ["min", "max"].map(|name| {
                let cell = metric("User", name)?;
                let kept = values(cell)?.is_some_and(|set| set.equivalent(&levels).unwrap());
                assert!(kept, "{name}");
                assert_eq!(derived_hash(cell)?, hash(cell)?, "{name}");
                hash(cell)
            }).into_iter().collect::<Result<Vec<_>>>()
        })
    };
    let (german, french) = (hashes("DE")?, hashes("FR")?);
    assert!(german.iter().zip(&french).all(|(german, french)| german != french));
    Ok(())
}

/// `latest` of a known key is a whole state, and an inverse chosen by a
/// discriminator still returns facts of the domain of its key.
#[test]
fn latest_is_widened_and_a_discriminated_inverse_is_exact() -> Result<()> {
    let hashes = |country: &str| -> Result<_> {
        let mut engine = Engine::memory()?;
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("model")?;
        let mut records = model(country);
        records.extend(history(sdk("Known", "known",
            json!({"receiver":at("Event:states"),"argument_count":0}))));
        records.extend([
            json!({"kind":"member","ref":at("latest"),"receiver":at("Known"),"name":"latest"}),
            read("code.0", "Selected", "code"),
            call("positive", "serial", "gt", json!([{"value":0}])),
        ]);
        declare(&engine, "model", records)?;
        engine.with(|| {
            let context = crate::context::current();
            let find = |name: &str| reference(&context.module_graph.borrow(), &json!(at(name)));
            let latest = find("latest")?;
            let result = context.store.require_cell(&latest)?.result.clone();
            assert!(matches!(result.value, Value::Metric(_)), "{:?}", result.value);
            let mut fetch = context.store.fetch();
            let states = Domain::dimension_cell(&find("Event:states")?, &mut fetch)?.unwrap();
            assert!(values(latest)?.is_none_or(|set| set.covers(&states).unwrap()));
            assert_eq!(derived_hash(latest)?, hash(latest)?);
            let inverse = crate::module_graph::cell_build::complete(crate::storage::CellFormula {
                operation: crate::storage::cell_operation::Operation::DiscriminatedInverse,
                inputs: [find("code.0")?, find("serial")?, find("positive")?]
                    .map(CellInput::Cell)
                    .to_vec(),
            })?;
            assert!(matches!(context.store.require_cell(&inverse)?.result.value, Value::Metric(_)));
            let selected = values(find("Selected")?)?.unwrap();
            let kept = values(inverse)?.is_some_and(|set| set.equivalent(&selected).unwrap());
            assert!(kept, "the inverse loses the domain of its key");
            Ok([hash(latest)?, hash(inverse)?])
        })
    };
    let (german, french) = (hashes("DE")?, hashes("FR")?);
    assert_eq!(german[0], french[0]);
    assert_ne!(german[1], french[1]);
    Ok(())
}

/// An edited condition is part of every type that depends on it, and a new
/// reader is not part of any.
#[test]
fn a_changed_selection_reaches_its_readers_and_a_new_reader_changes_no_row() -> Result<()> {
    const READS: [&str; 6] =
        ["partner", "partner_1", "partner_2", "helper", "helper_1", "helper_2"];
    let saved = Saved::new("edit");
    let mut engine = saved.open()?;
    let rows = |engine: &Engine| -> Result<Vec<(CellId, String, Vec<u8>)>> {
        engine.with(|| {
            let store = &crate::context::current().store;
            let mut cells = vec![object("Selected")?];
            for name in READS.into_iter().chain(["partner_tax", "helper_tax"]) {
                let cell = metric("Deal", name)?;
                cells.push(cell);
                if name.contains('_') {
                    cells.push(body(cell)?);
                }
            }
            cells.into_iter().map(|cell| Ok((cell, hash(cell)?, store.result_row(&cell)?))).collect()
        })
    };
    save(&mut engine, "model", model("DE"))?;
    let german = rows(&engine)?;
    // The reader partitions the same subject at its own condition.
    let named = |mut record: Json, key: &str, object: &str| {
        record[key] = json!({"$typeql_name":CellNameKey::object("fixture", object)});
        record
    };
    let reader = vec![
        named(read("country", "", "country"), "receiver", "User"),
        call("rest:test", "country", "ne", json!([{"value":"DE"}])),
        named(call("Rest", "", "filter", json!([arg("rest:test")])), "callee", "User"),
        named(read("partner", "", "partner_2"), "receiver", "Deal"),
        read("seen", "partner", "level"),
        publish("seen", "Deal", "seen"),
    ];
    save(&mut engine, "reader", reader)?;
    assert_eq!(rows(&engine)?, german, "an independent reader leaves saved rows alone");
    let seen = |engine: &Engine| {
        engine.with(|| -> Result<_> {
            let cell = metric("Deal", "seen")?;
            Ok((cell, hash(cell)?))
        })
    };
    let before = seen(&engine)?;

    // Other readers follow the edit although every static bound is the same.
    save(&mut engine, "model", model("FR"))?;
    let french = rows(&engine)?;
    for (index, ((old, before, _), (new, after, _))) in german.iter().zip(&french).enumerate() {
        assert_ne!(old, new, "{index}");
        // The two taxes are numbers on every deal in both models.
        assert_eq!(before != after, index < german.len() - 4, "{index}");
    }
    let after = seen(&engine)?;
    assert_ne!(after.0, before.0, "the dependent of another module is rebuilt");
    assert_eq!(after.1, before.1, "its own type is still a number");
    drop(engine);
    let mut engine = saved.open()?;
    assert_eq!(rows(&engine)?, french);
    save(&mut engine, "model", model("DE"))?;
    assert_eq!(rows(&engine)?, german, "the first text gives the first rows");
    Ok(())
}

/// A hash compares descriptions. Two selections with unequal hashes can share
/// users, so a metric of one stays readable, with null, through the other.
#[test]
fn unequal_hashes_do_not_prove_disjoint_selections() -> Result<()> {
    let mut engine = Engine::memory()?;
    let mut records = model("DE");
    records.extend(selection("Senior", "level", json!(7)));
    records.extend([
        field("chief", "Deal", json!(at("Senior"))),
        read("chief.0", "Deal", "chief"),
        read("chief.tax", "chief.0", "tax"),
        publish("chief_tax", "Deal", "chief.tax"),
    ]);
    save(&mut engine, "model", records)?;
    engine.with(|| {
        let (chief, partner) = (metric("Deal", "chief")?, metric("Deal", "partner")?);
        assert_ne!(hash(chief)?, hash(partner)?);
        let (chief, partner) = (values(chief)?.unwrap(), values(partner)?.unwrap());
        assert!(!chief.disjoint(&partner)?);
        assert!(!chief.covers(&partner)? && !partner.covers(&chief)?);
        assert!(nullable(metric("Deal", "chief_tax")?)?);
        Ok(())
    })
}
