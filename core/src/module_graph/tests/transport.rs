//! Transport addresses and source positions belong to a declaration packet only.
use super::{append_fixture, reference, row_fixture, CellId, Operation, Result};
use crate::{
    lua_boundary::{DeclarationLocation, DimensionInput, DisplayScope, ExpressionSite},
    storage::{CellInput, CellNameKey, ProjectName},
    Engine, Transaction,
};
use serde_json::json;

fn local_checks(session: u32, line: u64) -> Result<Vec<CellId>> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    let token = |n: u64| format!("@typeql:{session}:{}", line + n);
    let site = json!({"path":"fixture.lua","line":line});
    let records = vec![
        json!({"kind":"dimension","ref":token(0),"arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}},"name":"Item","location":site}),
        json!({"kind":"dimension","ref":token(1),"arguments":1,"name":"A","parent":token(0)}),
        json!({"kind":"dimension","ref":token(2),"arguments":1,"name":"B","parent":token(0)}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(3),"arguments":1,
            "parent":token(0),"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(4),"arguments":1,
            "parent":token(0),"location":{"path":"fixture.lua","line":line+1}}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(5),"arguments":1,
            "parent":token(1),"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(6),"arguments":1,
            "parent":token(99),"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(7),"arguments":1,
            "parent":format!("bad-{session}"),"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(8),"arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}},"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(9),"arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}},"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(10),"arguments":1,
            "parent":format!("{}:type",token(8)),"location":site}),
        json!({"kind":"sdk","name":"local_dimension","ref":token(11),"arguments":1,
            "parent":token(10),"location":site}),
        json!({"kind":"dimension","ref":token(12),"arguments":1,"name":"Published","parent":token(8)}),
    ];
    append_fixture(&engine, row_fixture(records))?;
    engine.with(|| {
        let context = crate::context::current();
        let graph = context.module_graph.borrow();
        let cells = (0..13)
            .map(|n| reference(&graph, &json!(token(n))))
            .collect::<Result<Vec<_>>>()?;
        assert_ne!(cells[1], cells[2], "published subsets remain nominal");
        assert_eq!(cells[3], cells[4], "one check per parent");
        assert_ne!(cells[3], cells[5], "different parents");
        let check = context.store.formula(&cells[3])?.unwrap();
        assert!(matches!(check.operation, Operation::CheckDimensionParent));
        assert_eq!(check.inputs, [CellInput::Cell(cells[0])]);
        assert_eq!(graph.error_message(&cells[3])?, None);
        assert_eq!(graph.error_message(&cells[5])?, None);
        assert_eq!(
            graph.error_message(&cells[6])?.unwrap(),
            "unresolved graph reference"
        );
        assert_eq!(
            graph.error_message(&cells[7])?.unwrap(),
            "invalid graph reference"
        );
        assert_eq!(cells[8], cells[9], "local root checks are structural");
        assert_ne!(cells[8], cells[0], "published roots remain nominal");
        let root = context.store.formula(&cells[8])?.unwrap();
        assert!(matches!(root.operation, Operation::CheckDimensionParent));
        assert!(root.inputs.is_empty());
        assert!(!context.store.cell_names()?.iter().any(|(key, name)| {
            matches!(key, CellNameKey::LocalValidation { .. }) && name.cell == cells[8]
        }));
        for cell in &cells[8..=11] {
            assert_eq!(graph.error_message(cell)?, None);
        }
        assert_eq!(
            graph.error_message(&cells[12])?.as_deref(),
            Some("dimension parent must be a built-in or declared base dimension")
        );
        Ok(cells)
    })
}

#[test]
fn local_parent_checks_and_reference_errors_are_structural() -> Result<()> {
    let first = local_checks(2, 11)?;
    assert_eq!(first, local_checks(9, 57)?);
    Ok(())
}

#[test]
fn repeated_failed_storage_requirements_share_the_same_binding() -> Result<()> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    let mut records = vec![json!({"kind":"sdk","name":"invalid","ref":"@typeql:failed",
        "message":"invalid table","location":{"path":"fixture.lua","line":2}})];
    for line in 3..=4 {
        records.push(
            json!({"kind":"sdk","name":"require_storage","ref":format!("@typeql:2:{line}"),
            "target":"@typeql:d","target_scope":{},"location":{"path":"fixture.lua","line":line},
            "options":{"kind":"table","entries":{"s:from":{"kind":"table","entries":{
                "n:1":{"reference":"@typeql:failed"}
            }}}}}),
        );
    }
    append_fixture(&engine, row_fixture(records))?;
    engine.with(|| {
        let context = crate::context::current();
        // The same first failure, but a different lag, view or remaining
        // source, describes a different requirement at its own site.
        for line in 5..=7 {
            let mut sources = vec![Some(DimensionInput::Address("@typeql:failed".into()))];
            if line == 7 {
                sources.push(Some(DimensionInput::Name {
                    key: CellNameKey::object("shop", "other"),
                }));
            }
            context.module_graph.borrow_mut().require_storage(
                &ExpressionSite {
                    reference: format!("@typeql:3:{line}"),
                    location: Some(DeclarationLocation {
                        path: "fixture.lua".into(),
                        line,
                    }),
                },
                DimensionInput::Address("@typeql:d".into()),
                &DisplayScope {
                    namespace: (line == 6).then(|| "other".into()),
                    ..Default::default()
                },
                Some(sources),
                (line == 5).then_some(60),
            )?;
        }
        let bindings = context
            .store
            .cell_names()?
            .into_iter()
            .filter(|(key, _)| matches!(key, CellNameKey::Project(ProjectName::Binding(_))))
            .collect::<Vec<_>>();
        let mut lines = bindings
            .iter()
            .map(|(_, binding)| binding.metadata.definition().unwrap().line)
            .collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, [3, 5, 6, 7]);
        assert!(bindings
            .iter()
            .all(|(_, binding)| binding.cell == bindings[0].1.cell));
        let cause = context
            .module_graph
            .borrow()
            .error_message(&bindings[0].1.cell)?;
        assert_eq!(cause.as_deref(), Some("invalid table"));
        Ok(())
    })
}

#[test]
fn failed_storage_requirements_ignore_source_order() -> Result<()> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    let mut records = Vec::new();
    for (line, table) in [(2, "@typeql:a"), (3, "@typeql:b")] {
        records.push(json!({"kind":"sdk","name":"invalid","ref":table,
            "message":format!("invalid table {line}"),"location":{"path":"fixture.lua","line":line}}));
    }
    for (line, a, b) in [(4, "@typeql:a", "@typeql:b"), (5, "@typeql:b", "@typeql:a")] {
        records.push(
            json!({"kind":"sdk","name":"require_storage","ref":format!("@typeql:2:{line}"),
            "target":"@typeql:d","target_scope":{},"location":{"path":"fixture.lua","line":line},
            "options":{"kind":"table","entries":{"s:from":{"kind":"table","entries":{
                "n:1":{"reference":a}, "n:2":{"reference":b}
            }}}}}),
        );
    }
    append_fixture(&engine, row_fixture(records))?;
    engine.with(|| {
        let context = crate::context::current();
        let graph = context.module_graph.borrow();
        let a = reference(&graph, &json!("@typeql:a"))?;
        let b = reference(&graph, &json!("@typeql:b"))?;
        assert_ne!(a, b);
        let bindings = context
            .store
            .cell_names()?
            .into_iter()
            .filter(|(key, _)| matches!(key, CellNameKey::Project(ProjectName::Binding(_))))
            .collect::<Vec<_>>();
        assert_eq!(bindings.len(), 1);
        let binding = &bindings[0].1;
        assert_eq!(binding.metadata.definition().unwrap().line, 4);
        let formula = context.store.formula(&binding.cell)?.unwrap();
        assert_eq!(formula.inputs[1], CellInput::Cell(a.min(b)));
        Ok(())
    })
}

#[test]
fn duplicate_default_namespace_uses_the_current_diagnostic_site() -> Result<()> {
    let run = |line: u64| -> Result<CellId> {
        let mut engine = Engine::memory()?;
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("model")?;
        let mut records = vec![json!({"kind":"namespace","ref":"@typeql:ns","name":"shop",
            "location":{"path":"fixture.lua","line":1}})];
        for at in [line, line + 1] {
            records.push(
                json!({"kind":"default_namespace","ref":format!("@typeql:2:{at}"),
                "path":"fixture.lua","top_level":true,"namespace":"@typeql:ns",
                "location":{"path":"fixture.lua","line":at}}),
            );
        }
        append_fixture(&engine, row_fixture(records))?;
        engine.with(|| {
            let store = &crate::context::current().store;
            let errors = store.cell_diagnostic_names(Some("model"))?;
            assert_eq!(errors.len(), 1);
            let error = &errors[0].1;
            assert!(store
                .cell_error_message(error)?
                .contains(&format!("already set at line {line};")));
            Ok(error.cell)
        })
    };
    assert_eq!(run(2)?, run(42)?);
    Ok(())
}
