use super::Result;
use crate::module_graph::identity_tests::{append_fixture, proven_fixture};
use crate::semantic_plan::{
    evaluation::when_fields, identity::BuiltinKind, values::StaticType, Type,
};
use crate::storage::{CellId, CellNameKey, CellUser};
use crate::{Engine, Transaction};
use serde_json::{json, Value};

fn base(engine: &Engine, flag: &str) -> Result<()> {
    append_fixture(
        engine,
        proven_fixture(json!({
            "builtins":[
                {"input":"number","name":"Number"},{"input":"integer","name":"Integer"},
                {"input":"boolean","name":"Bool"},{"input":"null","name":"Null"},
                {"input":"string","name":"String"},{"input":{"$typeql_builtin":"Unit"},"name":"Unit"},
                {"input":"time","name":"Time"},{"input":"duration","name":"Duration"},
                {"input":"calendar","name":"CalendarDuration"},{"input":"record","name":"Record"}
            ],
            "records":[
                {"kind":"namespace","ref":"@typeql:fixture","name":"fixture","location":{"path":"fixture.lua","line":1}},
                {"kind":"dimension","ref":"@typeql:d","name":"Deal","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
                {"kind":"export","ref":"@typeql:deal","namespace":"@typeql:fixture","name":"Deal",
                    "value":"@typeql:d","location":{"path":"fixture.lua","line":1}},
                {"kind":"field","ref":"@typeql:v","domain":"@typeql:d","name":"version","returns":"integer"},
                {"kind":"member","ref":"@typeql:version","receiver":"@typeql:d","name":"version","scope":{"namespace":"fixture"}},
                {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable",
                    "left":{"dimension":"boolean"},"right":{"dimension":"null"}},
                {"kind":"field","ref":"@typeql:flag","domain":"@typeql:d","name":"flag","returns":flag}
            ]
        })),
    )
}

// A later save retires the previous exports recorded for this module.
fn finish_module(engine: &Engine, name: &str) -> Result<()> {
    engine.save_module_return(crate::lua_boundary::ModuleSave {
        name: name.into(),
        path: format!("{name}.lua"),
        output: crate::lua_boundary::LuaValue::Literal(crate::datum::Datum::Boolean(true)),
        callables: Default::default(),
        conservative: Vec::new(),
    })?;
    engine.saved_name_scope_finish(name, false)
}

fn conditional(name: &str, when: Value) -> Value {
    json!({"kind":"field","ref":format!("@typeql:{name}"),"domain":"@typeql:d",
        "name":name,"returns":"number","options":{"kind":"table","entries":{"s:when":when}}})
}

fn inspect(engine: &Engine) -> Result<(CellId, CellId, CellId)> {
    engine.with(|| {
        let store = &crate::context::current().store;
        let base = store.cell_name("fixture", "Deal")?.unwrap().cell;
        let domain = store.cell_dimension_domain(&base)?.unwrap();
        let metric = |name: &str| -> Result<_> {
            let key = CellNameKey::metric("fixture", name, domain.key()?);
            Ok(store.cell_get_name(&key)?.unwrap().cell)
        };
        let version = metric("version")?;
        let discount = metric("discount")?;
        let source = store.require_cell(&discount)?;
        let predicate = source.formula.source_when().unwrap();
        let declared = source.formula.source_declared_type().unwrap();
        let number = Type::builtin(BuiltinKind::Number);
        assert!(matches!(store.require_result(&declared)?.r#type, StaticType::Set(dtype) if dtype == number));
        let StaticType::Metric(dtype) = &source.result.r#type else {
            panic!("expected a source field");
        };
        assert_eq!(&dtype.domain, domain.upper());
        assert_eq!(dtype.result, number.union(&Type::builtin(BuiltinKind::Null))?);
        assert!(store.cell_users(&predicate)?.contains(&CellUser::Cell(discount)));
        assert_eq!(
            when_fields(predicate, &mut store.fetch())?,
            [version, metric("flag")?].into()
        );
        Ok((version, discount, metric("copy")?))
    })
}

#[test]
fn editing_when_rebuilds_saved_readers_without_changing_the_metric_key() -> Result<()> {
    let mut engine = Engine::memory()?;
    let mut snapshots = Vec::new();
    for threshold in [2, 3] {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("contract")?;
        engine.saved_name_scope("contract", false, true)?;
        base(&engine, "@typeql:nullable")?;
        append_fixture(
            &engine,
            proven_fixture(json!({"records":[
                {"kind":"call","ref":"@typeql:modern","callee":"@typeql:version","method":"gte","arguments":[{"value":threshold}]},
                {"kind":"call","ref":"@typeql:allowed","callee":"@typeql:version","method":"is_not","arguments":[{"value":4},{"value":5}]},
                {"kind":"call","ref":"@typeql:both","callee":"@typeql:modern","method":"and_","arguments":[{"reference":"@typeql:allowed"}]},
                {"kind":"call","ref":"@typeql:when","callee":"@typeql:both","method":"and_","arguments":[{"reference":"@typeql:flag"}]},
                conditional("discount", json!({"reference":"@typeql:when"}))
            ]})),
        )?;
        finish_module(&engine, "contract")?;
        if threshold == 2 {
            engine.saved_name_scope("reader", false, true)?;
            append_fixture(
                &engine,
                proven_fixture(json!({"records":[
                    {"kind":"member","ref":"@typeql:read","receiver":"@typeql:d","name":"discount","scope":{"namespace":"fixture"}},
                    {"kind":"formula","ref":"@typeql:copy","name":"copy","qualified":true,
                        "domain":{"$typeql_name":{"kind":"object","value":{"namespace":"fixture","name":"Deal"}}},
                        "formula":{"reference":"@typeql:read"},"location":{"path":"reader.lua","line":2}}
                ]})),
            )?;
            finish_module(&engine, "reader")?;
        }
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        snapshots.push(inspect(&engine)?);
        engine.command(Transaction::Commit)?;
    }
    let (version, discount, copy) = snapshots[0];
    assert_eq!(snapshots[1].0, version);
    assert_ne!(snapshots[1].1, discount);
    assert_ne!(snapshots[1].2, copy);
    Ok(())
}

#[test]
fn changing_a_when_input_type_invalidates_and_repairs_the_saved_declaration() -> Result<()> {
    let mut engine = Engine::memory()?;
    for (revision, flag) in ["boolean", "integer", "@typeql:nullable"]
        .into_iter()
        .enumerate()
    {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("base")?;
        engine.saved_name_scope("base", false, true)?;
        base(&engine, flag)?;
        finish_module(&engine, "base")?;
        if revision == 0 {
            engine.saved_name_scope("contract", false, true)?;
            append_fixture(
                &engine,
                proven_fixture(json!({"records":[
                    {"kind":"member","ref":"@typeql:enabled","receiver":"@typeql:d","name":"flag","scope":{"namespace":"fixture"}},
                    conditional("discount", json!({"reference":"@typeql:enabled"}))
                ]})),
            )?;
            finish_module(&engine, "contract")?;
        }
        engine.saved_names_finish()?;
        if flag == "integer" {
            let errors = engine.declaration_diagnostics(None)?;
            assert!(
                errors
                    .iter()
                    .any(|e| e.message.contains("when") && e.message.contains("Bool")),
                "{errors:?}"
            );
        } else {
            engine.validate_declarations()?;
        }
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

#[test]
fn false_is_a_real_input_and_when_never_specializes_a_declaration_key() -> Result<()> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("contract")?;
    base(&engine, "@typeql:nullable")?;
    let first = conditional("fee", json!({"value":false}));
    append_fixture(&engine, proven_fixture(json!({"records":[first]})))?;
    engine.validate_declarations()?;
    engine.with(|| {
        let store = &crate::context::current().store;
        let base = store.cell_name("fixture", "Deal")?.unwrap().cell;
        let key = store.cell_dimension_domain(&base)?.unwrap().key()?;
        let fee = store
            .cell_get_name(&CellNameKey::metric("fixture", "fee", key))?
            .unwrap();
        assert!(store
            .require_cell(&fee.cell)?
            .formula
            .source_when()
            .is_some());
        Ok::<_, crate::CoreError>(())
    })?;
    let mut second = conditional("fee", json!({"value":true}));
    second["ref"] = json!("@typeql:second");
    append_fixture(&engine, proven_fixture(json!({"records":[second]})))?;
    engine.saved_names_finish()?;
    let error = engine.validate_declarations().unwrap_err().to_string();
    assert!(
        error.contains("duplicate") && error.contains("fee"),
        "{error}"
    );
    Ok(())
}

#[test]
fn invalid_predicates_are_rejected_without_storage_or_readers() -> Result<()> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("contract")?;
    base(&engine, "@typeql:nullable")?;
    append_fixture(
        &engine,
        proven_fixture(json!({"records":[
            {"kind":"dimension","ref":"@typeql:other","name":"Other","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"field","ref":"@typeql:foreign","domain":"@typeql:other","name":"flag","returns":"boolean"},
            {"kind":"field","ref":"@typeql:parent","domain":"@typeql:d","name":"parent","returns":"@typeql:d"},
            {"kind":"member","ref":"@typeql:chained","receiver":"@typeql:parent","name":"flag","scope":{"namespace":"fixture"}},
            {"kind":"call","ref":"@typeql:lag","callee":"@typeql:flag","method":"lag",
                "arguments":[{"kind":"table","entries":{"s:order_by":{"reference":"@typeql:v"}}}]},
            {"kind":"call","ref":"@typeql:sum","callee":"@typeql:v","method":"sum","arguments":[]},
            {"kind":"call","ref":"@typeql:aggregate","callee":"@typeql:sum","method":"gt","arguments":[{"value":0}]},
            {"kind":"call","ref":"@typeql:dynamic","callee":"@typeql:v","method":"is","arguments":[{"reference":"@typeql:v"}]},
            {"kind":"call","ref":"@typeql:selected","callee":"@typeql:d","method":"filter","arguments":[{"reference":"@typeql:flag"}]},
            conditional("discount", json!({"reference":"@typeql:flag"})),
            {"kind":"call","ref":"@typeql:conditional","callee":"@typeql:discount","method":"is_not","arguments":[]}
        ]})),
    )?;
    engine.validate_declarations()?;
    for predicate in [
        "v",
        "foreign",
        "chained",
        "lag",
        "aggregate",
        "dynamic",
        "conditional",
    ] {
        let name = format!("invalid_{predicate}");
        let field = conditional(&name, json!({"reference":format!("@typeql:{predicate}")}));
        append_fixture(&engine, proven_fixture(json!({"records":[field]})))?;
        let error = engine
            .check_references(&[format!("@typeql:{name}")])
            .unwrap_err()
            .to_string();
        assert!(error.contains("when"), "{predicate}: {error}");
    }
    let mut inverse = conditional("bad_inverse", json!({"reference":"@typeql:flag"}));
    inverse["options"]["entries"]["s:inverse"] = json!({"value":true});
    let mut filtered = conditional("bad_receiver", json!({"reference":"@typeql:flag"}));
    filtered["domain"] = json!("@typeql:selected");
    append_fixture(
        &engine,
        proven_fixture(json!({"records":[
            inverse, filtered,
            {"kind":"member","ref":"@typeql:self","receiver":"@typeql:d","name":"self_test","scope":{"namespace":"fixture"}},
            conditional("self_test", json!({"reference":"@typeql:self"}))
        ]})),
    )?;
    engine.saved_names_finish()?;
    let error = engine.validate_declarations().unwrap_err().to_string();
    for expected in [
        "invertible",
        "declared base",
        "cyclic metric names",
        "self_test",
    ] {
        assert!(error.contains(expected), "{expected}: {error}");
    }
    Ok(())
}
