//! A Unit local key supplies no physical columns. The nominal population may
//! nevertheless be empty, unlike the built-in Unit dimension itself.
use crate::{
    module_graph::identity_tests::{append_fixture, proven_fixture},
    storage::bindings::{BindingKind, Contract},
    Engine, Transaction,
};
use serde_json::json;

fn fixture(explicit: bool, rows: Option<&[i64]>) -> super::Result<Engine> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("settings")?;
    let mut storage = json!({
        "s:database":{"value":"main"},
        "s:table":{"value":"settings"}
    });
    if explicit {
        storage["s:key"] = json!({"kind":"table","entries":{"n:1":{"value":"V"}}});
    }
    let mut fixture = proven_fixture(json!({
        "builtins":[
            {"name":"Number","input":"number"},{"name":"String","input":"string"},
            {"name":"Bool","input":"boolean"},{"name":"Null","input":"null"},
            {"name":"Unit","input":{"$typeql_builtin":"Unit"}},
            {"name":"Record","input":"record"},{"name":"Integer","input":"integer"},
            {"name":"Time","input":"time"},{"name":"Duration","input":"duration"},
            {"name":"CalendarDuration","input":"calendar"}
        ],
        "records":[
            {"kind":"dimension","ref":"@typeql:d","name":"Settings","arguments":1,
                "options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Unit"}}}}},
            {"kind":"field","ref":"@typeql:v","name":"value","domain":"@typeql:d",
                "returns":"number"},
            {"kind":"call","ref":"@typeql:positive","callee":"@typeql:v",
                "method":"gt","arguments":[{"value":0}]},
            {"kind":"namespace","ref":"@typeql:db","name":"dwh",
                "location":{"path":"fixture.lua","line":2}},
            {"kind":"export","ref":"@typeql:t","namespace":"@typeql:db","name":"Settings",
                "location":{"path":"fixture.lua","line":3},
                "table":{"domain":"@typeql:d","storage":{"kind":"table","entries":storage},
                "row_inverse":[{"reference":"@typeql:positive"}],
                "columns":[{"name":"V","value":{"reference":"@typeql:v"}}],"scope":{}}},
            {"kind":"sdk","name":"require_storage","ref":"@typeql:storage",
                "location":{"path":"fixture.lua","line":4},"target":"@typeql:d",
                "target_scope":{"namespace":"fixture"},"options":{"kind":"table","entries":{}}}
        ]
    }));
    if let Some(rows) = rows {
        let entries = rows
            .iter()
            .enumerate()
            .map(|(index, value)| {
                (
                    format!("n:{}", index + 1),
                    json!({"kind":"table","entries":{"s:V":{"value":value}}}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let table = fixture["records"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find_map(|r| r.get_mut("table"))
            .unwrap();
        table.as_object_mut().unwrap().remove("storage");
        table["catalog"] = json!({"kind":"table","entries":{
            "s:schema":{"dimension":"@typeql:d"},
            "s:rows":{"kind":"table","entries":entries}
        }});
    }
    append_fixture(&engine, fixture)?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)?;
    Ok(engine)
}

#[test]
fn nominal_singleton_catalog_counts_matches_at_publication() -> super::Result<()> {
    fixture(false, Some(&[-1, 0]))?;
    fixture(false, Some(&[-1, 0, 1]))?;
    let error = fixture(false, Some(&[-1, 1, 2]))
        .err()
        .expect("two matches");
    assert!(
        error.to_string().contains("at most one qualifying row"),
        "{error}"
    );
    Ok(())
}

#[test]
fn nominal_singleton_reads_and_checks_only_qualifying_rows() -> super::Result<()> {
    for explicit in [false, true] {
        let engine = fixture(explicit, None)?;
        let read = engine.with(|| -> super::Result<_> {
            let store = &crate::context::current().store;
            let tables = store.published_bindings(BindingKind::Table)?;
            let Contract::Representation(table) = &tables[0].1.contract else {
                panic!("expected a representation")
            };
            let root = table.domain.cell(store)?;
            let metric = table.equations(store)?[0].target;
            crate::sql::planner::compile_metrics(store, &root, vec![("observed".into(), metric)])
        })?;
        let tests = engine.published()?.data_tests()?;
        let expected = if explicit {
            "unit_cardinality"
        } else {
            "row_key"
        };
        let check = tests
            .iter()
            .find(|t| t.check == expected)
            .expect("cardinality check");
        let sql = check.sql.as_deref().expect("query");
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE settings (V INTEGER)")
            .unwrap();
        let count = |sql: &str| {
            db.query_row(&format!("SELECT count(*) FROM ({sql})"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or_else(|e| panic!("{e}: {sql}"))
        };
        assert_eq!(count(sql), 0, "{sql}");
        assert_eq!(count(&read.sql), 0, "{}", read.sql);
        db.execute_batch("INSERT INTO settings VALUES (-1),(0),(1)")
            .unwrap();
        assert_eq!(count(sql), 0, "{sql}");
        assert_eq!(count(&read.sql), 1, "{}", read.sql);
        db.execute_batch("INSERT INTO settings VALUES (2)").unwrap();
        assert_eq!(count(sql), 1, "{sql}");
    }
    Ok(())
}
