use super::*;
use crate::{
    sql::{
        planner::refresh_reads::{project, RefreshReads},
        relation::{self, Dialect, From, RelationRef, Select},
    },
    storage::bindings::{BindingKind, Contract, Representation},
};
use rusqlite::Connection;
use serde_json::json;

fn output(db: &Connection, query: &str) -> Vec<(i64, Option<i64>)> {
    let mut statement = db.prepare(query).unwrap_or_else(|e| panic!("{e}\n{query}"));
    let mut rows = statement
        .query_map([], |row| {
            let value = row.get::<_, Option<f64>>(1)?.map(|number| {
                assert_eq!(number.fract(), 0.0);
                number as i64
            });
            Ok((row.get(0)?, value))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    rows.sort();
    rows
}

fn evaluate(db: &Connection, table: &str, expression: Sql) -> Result<Vec<(i64, Option<i64>)>> {
    let mut select = Select::new(vec![
        Sql::column("d", "ID", PhysicalType::Int, false).aliased("id"),
        expression.aliased("result"),
    ]);
    select.from = Some(From::aliased(RelationRef::Table(table.into()), "d"));
    let query = select.query();
    relation::print_for(&[], &query, Dialect::Snowflake)?;
    Ok(output(
        db,
        &relation::print_for(&[], &query, Dialect::Sqlite)?,
    ))
}

#[test]
fn nullable_predicate_and_zero_observation_are_independent() -> Result<()> {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, active, observed);
             INSERT INTO raw VALUES
             (1,1,0), (2,1,NULL), (3,0,0), (4,0,NULL), (5,NULL,0), (6,NULL,NULL);",
        )
        .unwrap();
        let predicate = Sql::column("d", "active", PhysicalType::Bool, true);
        let value = Sql::column("d", "observed", PhysicalType::Int, true);
        for required in [true, false] {
            let bad = invalid_when(predicate.clone(), value.clone(), None, required);
            assert_eq!(
                evaluate(&db, "raw", bad)?,
                [
                    (1, Some(0)),
                    (2, Some(i64::from(required))),
                    (3, Some(1)),
                    (4, Some(0)),
                    (5, Some(1)),
                    (6, Some(0)),
                ]
            );
        }
        Ok(())
    })
}

#[test]
fn version_checks_are_positive_and_honor_closed_sets() -> Result<()> {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, v);
             INSERT INTO raw VALUES (1,NULL), (2,-1), (3,0), (4,1), (5,2), (6,3), (7,4);",
        )
        .unwrap();
        for versions in [Some(&[1, 3][..]), None] {
            let v = Sql::column("d", "v", PhysicalType::Int, true);
            let extra = Some(i64::from(versions.is_some()));
            assert_eq!(
                evaluate(&db, "raw", invalid_version(v, versions))?,
                [
                    (1, Some(1)),
                    (2, Some(1)),
                    (3, Some(1)),
                    (4, Some(0)),
                    (5, extra),
                    (6, Some(0)),
                    (7, extra),
                ]
            );
        }
        db.execute_batch("DELETE FROM raw; INSERT INTO raw VALUES (1,1.5), (2,2.0), (3,NULL);")
            .unwrap();
        let raw = Sql::column("d", "v", PhysicalType::Decimal, true);
        assert_eq!(
            evaluate(&db, "raw", invalid_version(raw, None))?,
            [(1, Some(1)), (2, Some(0)), (3, Some(1))]
        );
        Ok(())
    })
}

enum Binding {
    Direct,
    OnlyCopy,
    Integer,
    Computed,
    Both,
}

/// The checked property is either directly bound or recovered by rule 5.
/// The direct table also contains an untrustworthy copy of the condition.
fn model(
    binding: Binding,
    inspect: impl FnOnce(&Store, &str, &Representation, CellId) -> Result<()>,
) -> Result<()> {
    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("checks")?;
    let location = json!({"path":"fixture.lua","line":1});
    let number = json!({"$typeql_builtin":"Number"});
    let integer = json!({"$typeql_refinement":number,"predicate":"integer"});
    let computed = matches!(binding, Binding::Computed);
    let result = if matches!(binding, Binding::Integer) {
        &integer
    } else {
        &number
    };
    let mut builtins = [
        "Number",
        "String",
        "Null",
        "Bool",
        "Record",
        "Time",
        "TimeOfDay",
        "Duration",
        "CalendarDuration",
        "Unit",
    ]
    .map(|name| json!({"name":name,"input":{"$typeql_builtin":name}}))
    .to_vec();
    builtins.push(json!({"name":"Integer","input":integer}));
    let mut columns = vec![
        json!({"name":"ID","value":{"reference":"@typeql:id"}}),
        json!({"name":"RAW_VERSION","value":{"reference":"@typeql:v"}}),
        json!({"name":"RAW_STATUS","value":{"reference":"@typeql:s"}}),
    ];
    if matches!(binding, Binding::OnlyCopy) {
        columns.retain(|column| column["name"] != "RAW_VERSION");
    }
    if matches!(binding, Binding::Both) {
        columns.push(json!({"name":"MIXED","value":{"reference":"@typeql:mixed"}}));
    }
    if computed || matches!(binding, Binding::Both) {
        columns.push(json!({"name":"ENCODED","value":{"reference":"@typeql:encoded"}}));
    }
    if !computed {
        columns.push(json!({"name":"OBSERVED","value":{"reference":"@typeql:f"}}));
        columns.push(json!({"name":"COPY","value":{"reference":"@typeql:p"}}));
    }
    let records = vec![
        json!({"kind":"namespace","ref":"@typeql:ns","name":"dwh","location":location}),
        json!({"kind":"dimension","ref":"@typeql:d","namespace":"shop","name":"Deal","arguments":0,"location":location}),
        json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d","namespace":"shop","name":"id",
            "returns":integer,"location":location,"options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:v","domain":"@typeql:d","namespace":"shop","name":"version","returns":integer,"location":location}),
        json!({"kind":"field","ref":"@typeql:s","domain":"@typeql:d","namespace":"shop","name":"status","returns":{"$typeql_builtin":"String"},"location":location}),
        json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:v","method":"gte","arguments":[{"value":2}]}),
        json!({"kind":"call","ref":"@typeql:active","callee":"@typeql:s","method":"is","arguments":[{"value":"paid"},{"value":"open"}]}),
        json!({"kind":"call","ref":"@typeql:p","callee":"@typeql:modern","method":"and_","arguments":[{"reference":"@typeql:active"}]}),
        json!({"kind":"field","ref":"@typeql:f","domain":"@typeql:d","namespace":"shop","name":"discount","returns":result,
            "location":location,"options":{"kind":"table","entries":{"s:when":{"reference":"@typeql:p"}}}}),
        json!({"kind":"binary","ref":"@typeql:encoded","operator":"+","left":{"reference":"@typeql:f"},"right":{"value":1}}),
        json!({"kind":"binary","ref":"@typeql:mixed","operator":"+","left":{"reference":"@typeql:f"},"right":{"reference":"@typeql:v"}}),
        json!({"kind":"export","ref":"@typeql:table","namespace":"@typeql:ns","name":"deals","location":location,
            "table":{"domain":"@typeql:d","storage":{"kind":"table","entries":{
                "s:database":{"value":"main"},"s:table":{"value":"DEALS"}}},
              "columns":columns,"scope":{}}}),
    ];
    engine.name_facts(
        serde_json::from_value(json!({"builtins":builtins,"records":records})).unwrap(),
        false,
    )?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(crate::Transaction::Commit)?;
    engine.with(|| {
        let store = &crate::context::current().store;
        let tables = store.published_bindings(BindingKind::Table)?;
        let [(binding, published)] = tables.as_slice() else {
            panic!("expected one table");
        };
        let Contract::Representation(table) = &published.contract else {
            panic!("expected a representation")
        };
        let slot = if computed { "ENCODED" } else { "OBSERVED" };
        let mut field = table
            .equations(store)?
            .into_iter()
            .find(|eq| eq.label == slot)
            .unwrap()
            .target;
        if computed {
            let cell = store.require_cell(&field)?;
            field = crate::semantic_plan::subject::cells(&cell.formula)[0];
        }
        relation::with_interning(|| inspect(store, binding, table, field))
    })
}

#[test]
fn a_stored_predicate_cannot_mask_an_invalid_physical_value() -> Result<()> {
    model(Binding::Direct, |store, binding, table, _| {
        let checks = checks(store, &TestRelation::new(store, binding, table)?)?;
        let [check] = checks.as_slice() else {
            panic!("expected one condition, got {checks:?}")
        };
        assert_eq!(check.inputs, ["RAW_STATUS", "RAW_VERSION"]);
        let bad = check.violation(store, |name| {
            let carrier = match name {
                "RAW_VERSION" => PhysicalType::Int,
                "RAW_STATUS" => PhysicalType::Text,
                "OBSERVED" => PhysicalType::Decimal,
                _ => panic!("unexpected field {name}"),
            };
            Ok(Sql::column("d", name, carrier, true))
        })?;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_VERSION, RAW_STATUS, OBSERVED);
             INSERT INTO raw VALUES (1,1,'paid',0), (2,2,'open',0), (3,2,'paid',NULL),
             (4,3,'draft',0), (5,NULL,'paid',0), (6,NULL,'paid',NULL);",
        )
        .unwrap();
        assert_eq!(
            evaluate(&db, "raw", bad)?,
            [
                (1, Some(1)),
                (2, Some(0)),
                (3, Some(1)),
                (4, Some(1)),
                (5, Some(1)),
                (6, Some(0)),
            ]
        );
        Ok(())
    })
}

#[test]
fn history_products_preserve_nullability_and_correlated_alternatives() -> Result<()> {
    use crate::storage::cell_operation::Datum;
    model(Binding::Direct, |store, binding, table, _| {
        let relation = TestRelation::new(store, binding, table)?;
        let integer = relation.columns["ID"].clone();
        let null = Type::builtin(BuiltinKind::Null);
        let integer = integer.without_null(&null)?;
        let literal = |i| integer.literal(&Datum::Integer(i));
        let choices = literal(1)?
            .product(&literal(2)?)
            .union(&literal(3)?.product(&literal(4)?))?;
        let optional = integer.union(&null)?;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_VERSION);
             INSERT INTO raw VALUES (1,2),(1,4),(1,NULL),(3,4),(7,NULL),(NULL,NULL),(NULL,2);",
        )
        .unwrap();
        let paths = BTreeMap::from([
            ("ID".into(), vec!["id".into(), "1".into()]),
            ("RAW_VERSION".into(), vec!["id".into(), "2".into()]),
        ]);
        for (declared, expected) in [
            (choices, [0, 1, 1, 0, 1, 1, 1]),
            (
                integer.product(&integer).union(&null)?,
                [0, 0, 1, 0, 1, 0, 1],
            ),
            (integer.product(&optional), [0, 0, 0, 0, 0, 1, 1]),
            (optional.product(&optional), [0, 0, 0, 0, 0, 0, 0]),
        ] {
            let problems = history::promises(
                store,
                &relation,
                true,
                &declared,
                &BTreeMap::new(),
                &paths,
                Sql::int(1),
                |name| Ok(Sql::column("d", name, PhysicalType::Int, true)),
            )?;
            let (bad, _, _) = problems
                .iter()
                .find(|(_, _, message)| message == "invalid tuple for id")
                .unwrap();
            let mut query = Select::new(vec![
                Sql::column("d", "rowid", PhysicalType::Int, false).aliased("id"),
                bad.clone().aliased("invalid"),
            ]);
            query.from = Some(From::aliased(RelationRef::Table("raw".into()), "d"));
            let query = query.query();
            relation::print_for(&[], &query, Dialect::Snowflake)?;
            let violations = output(&db, &relation::print_for(&[], &query, Dialect::Sqlite)?);
            assert_eq!(
                violations
                    .into_iter()
                    .map(|(_, v)| v.unwrap())
                    .collect::<Vec<_>>(),
                expected
            );
        }
        Ok(())
    })
}

#[test]
fn history_when_is_checked_against_unmasked_branch_inputs() -> Result<()> {
    model(Binding::Direct, |store, binding, table, _| {
        let relation = TestRelation::new(store, binding, table)?;
        let mut fields = BTreeMap::new();
        let mut paths = BTreeMap::new();
        for eq in &relation.equations {
            if let Some(field) = fact::direct_field(eq.target, &mut store.fetch())? {
                fields.insert(eq.label.clone(), field);
                paths.insert(eq.label.clone(), vec![eq.label.clone()]);
            }
        }
        let problems = history::promises(
            store,
            &relation,
            true,
            &relation.columns["ID"],
            &BTreeMap::from([(1, fields)]),
            &paths,
            Sql::column("d", "BRANCH", PhysicalType::Int, true),
            |name| {
                Ok(Sql::column(
                    "d",
                    name,
                    PhysicalType::logical(&relation.columns[name])?,
                    true,
                ))
            },
        )?;
        let (bad, _, _) = problems
            .iter()
            .find(|(_, kind, _)| *kind == HistoryCheck::When)
            .expect("branch condition");
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, BRANCH, RAW_VERSION, RAW_STATUS, OBSERVED);
             INSERT INTO raw VALUES (1,1,1,'paid',0),(2,1,2,'open',0),
             (3,1,2,'paid',NULL),(4,1,2,NULL,0),(5,2,2,'paid',NULL);",
        )
        .unwrap();
        assert_eq!(
            evaluate(&db, "raw", bad.clone())?,
            [
                (1, Some(1)),
                (2, Some(0)),
                (3, Some(1)),
                (4, Some(1)),
                (5, Some(0))
            ]
        );
        Ok(())
    })
}

#[test]
fn recovered_value_is_guarded_without_filtering_outside_facts() -> Result<()> {
    model(Binding::Computed, |store, _, table, field| {
        let domain = table.domain.cell(store)?;
        let mut reads = RefreshReads::new("main.output".into(), Dialect::Sqlite);
        reads.pin("main.DEALS", "main.raw")?;
        let id = table
            .equations(store)?
            .into_iter()
            .find(|eq| eq.label == "ID")
            .unwrap()
            .target;
        let mut ctes = Vec::new();
        let input = project(
            store,
            &LocalCells::new(),
            &domain,
            &[
                ("id".into(), id, PhysicalType::Int),
                ("discount".into(), field, PhysicalType::Decimal),
            ],
            &reads,
            None,
            &mut ctes,
        )?;
        let mut select = Select::new(vec![
            Sql::column("d", "id", PhysicalType::Int, false).aliased("id"),
            Sql::column("d", "discount", PhysicalType::Decimal, true).aliased("discount"),
        ]);
        select.from = Some(From::aliased(input, "d"));
        let query = select.query();
        let sql = relation::print_for(&ctes, &query, Dialect::Sqlite)?;
        relation::print_for(&ctes, &query, Dialect::Snowflake)?;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_VERSION, RAW_STATUS, ENCODED);
             INSERT INTO raw VALUES (1,1,'paid',20), (2,2,'open',1), (3,3,'draft',6), (4,3,'paid',9);"
        ).unwrap();
        assert_eq!(
            output(&db, &sql),
            [(1, None), (2, Some(0)), (3, None), (4, Some(8)),],
            "{sql}"
        );
        Ok(())
    })
}

#[test]
fn integer_keeps_its_physical_carrier_only_for_ingestion() -> Result<()> {
    model(Binding::Integer, |store, binding, table, _| {
        let read = |name: &str, numeric| {
            let carrier = match name {
                "RAW_VERSION" | "OBSERVED" => numeric,
                "RAW_STATUS" => PhysicalType::Text,
                _ => panic!("unexpected field {name}"),
            };
            Ok(Sql::column("d", name, carrier, true))
        };
        let problems = violations(store, &TestRelation::new(store, binding, table)?, |name| {
            read(name, PhysicalType::Int)
        })?;
        let [(problem, _)] = problems.as_slice() else {
            panic!("expected one conditional integer")
        };
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_VERSION, RAW_STATUS, OBSERVED);
             INSERT INTO raw VALUES (1,1,'paid',0), (2,2,'open',0), (3,2,'paid',NULL),
             (4,3,'draft',NULL);",
        )
        .unwrap();
        assert_eq!(
            evaluate(&db, "raw", problem.clone())?,
            [(1, Some(1)), (2, Some(0)), (3, Some(1)), (4, Some(0))]
        );

        // An independent data test has no prior evidence of integrality.
        let checks = checks(store, &TestRelation::new(store, binding, table)?)?;
        let bad = checks[0].violation(store, |name| read(name, PhysicalType::Decimal))?;
        db.execute_batch("INSERT INTO raw VALUES (5,2,'paid',0.25), (6,3,'open',1.0);")
            .unwrap();
        assert_eq!(
            evaluate(&db, "raw", bad.clone())?,
            [
                (1, Some(1)),
                (2, Some(0)),
                (3, Some(1)),
                (4, Some(0)),
                (5, Some(1)),
                (6, Some(0))
            ]
        );
        let mut select = Select::new(vec![bad.aliased("bad")]);
        select.from = Some(From::aliased(RelationRef::Table("raw".into()), "d"));
        let sql = relation::print_for(&[], &select.query(), Dialect::Snowflake)?;
        assert!(sql.contains("FLOOR"), "{sql}");
        Ok(())
    })
}

#[test]
fn shared_predicate_rewrite_work_is_linear_and_scoped_to_its_inputs() -> Result<()> {
    use crate::interrupt::{cancel_after, WorkCounters, WorkKind};
    use crate::storage::{
        cell_operation::{Argument, Method, Operation},
        CellFormula, CellInput,
    };

    model(Binding::Direct, |store, binding, table, field| {
        let relation = TestRelation::new(store, binding, table)?;
        let mut cells = cells_for(store)?;
        let (mut rows, _) = super::super::test_rows(&mut cells, &relation)?;
        let declaration = fact::direct_field(field, &mut store.fetch())?.unwrap();
        let mut predicate = store
            .require_cell(&declaration)?
            .formula
            .source_when()
            .unwrap();
        const DEPTH: u64 = 20;
        for _ in 0..DEPTH {
            predicate = rows.cells.put(CellFormula {
                operation: Operation::Call {
                    method: Method::And,
                    arguments: vec![Argument::Input(1)],
                },
                inputs: vec![CellInput::Cell(predicate); 2],
            })?;
        }

        let rewrite = |rows: &mut TestRows<'_, '_>| {
            let operands = relation
                .equations
                .iter()
                .filter(|eq| matches!(eq.label.as_str(), "RAW_VERSION" | "RAW_STATUS"));
            rows.rewrite(operands, &[predicate])
        };
        assert!(cancel_after(0, || rewrite(&mut rows)).is_err());
        let counters = WorkCounters::default();
        let _scope = counters.enter();
        assert!(cancel_after(20_000, || rewrite(&mut rows))?[0].is_some());
        let pairs = counters.count(WorkKind::RecoveryPairs);
        assert!(
            pairs > 0 && pairs <= 128 * DEPTH,
            "{pairs} term comparisons"
        );
        assert_eq!(rows.rewrite(std::iter::empty(), &[predicate])?, [None]);
        Ok(())
    })
}

#[test]
fn recovered_value_is_checked_before_applying_the_read_guard() -> Result<()> {
    model(Binding::Computed, |store, binding, table, _| {
        let checks = checks(store, &TestRelation::new(store, binding, table)?)?;
        let [check] = checks.as_slice() else {
            panic!("expected one condition, got {checks:?}")
        };
        assert_eq!(check.source, ["ENCODED"]);
        assert_eq!(check.inputs, ["RAW_STATUS", "RAW_VERSION"]);
        let problem = check.violation(store, |name| {
            let carrier = match name {
                "RAW_VERSION" | "ENCODED" => PhysicalType::Decimal,
                "RAW_STATUS" => PhysicalType::Text,
                _ => panic!("unexpected field {name}"),
            };
            Ok(Sql::column("d", name, carrier, true))
        })?;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_VERSION, RAW_STATUS, ENCODED);
             INSERT INTO raw VALUES (1,1,'paid',20), (2,2,'open',1), (3,3,'draft',6),
             (4,3,'paid',9), (5,3,'paid',NULL), (6,1,'draft',NULL);",
        )
        .unwrap();
        assert_eq!(
            evaluate(&db, "raw", problem)?,
            [
                (1, Some(1)),
                (2, Some(0)),
                (3, Some(1)),
                (4, Some(0)),
                (5, Some(1)),
                (6, Some(0))
            ]
        );
        Ok(())
    })
}

#[test]
fn stored_condition_cannot_replace_a_missing_argument() -> Result<()> {
    model(Binding::OnlyCopy, |store, binding, table, _| {
        let checks = checks(store, &TestRelation::new(store, binding, table)?)?;
        let [check] = checks.as_slice() else {
            panic!("expected one unavailable condition, got {checks:?}")
        };
        assert_eq!(check.source, ["OBSERVED"]);
        assert!(check.reason.is_some());
        assert_eq!(check.rule, Rule::Unavailable);
        Ok(())
    })
}

#[test]
fn incoming_checks_each_reversible_slot_before_later_updates_replace_it() -> Result<()> {
    model(Binding::Both, |store, binding, table, _| {
        let problems = violations(store, &TestRelation::new(store, binding, table)?, |name| {
            let carrier = match name {
                "RAW_VERSION" => PhysicalType::Int,
                "RAW_STATUS" => PhysicalType::Text,
                "OBSERVED" | "ENCODED" => PhysicalType::Decimal,
                _ => panic!("unexpected field {name}"),
            };
            Ok(Sql::column("d", name, carrier, true))
        })?;
        // MIXED = discount + version cannot recover discount from that
        // slot alone. It does not generate a third applicability check.
        assert_eq!(problems.len(), 2);
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, seq, RAW_VERSION, RAW_STATUS, OBSERVED, ENCODED);
             INSERT INTO raw VALUES
             (1,1,1,'paid',NULL,6), (1,2,1,'paid',NULL,NULL),
             (2,1,2,'open',0,NULL), (2,2,2,'open',0,1),
             (3,1,1,'paid',0,NULL), (4,1,2,'open',NULL,1);",
        )
        .unwrap();
        let failures = |name: &str| {
            let (problem, _) = problems
                .iter()
                .find(|(_, message)| message == &format!("condition violated for {name}"))
                .unwrap();
            let mut select = Select::new(vec![
                Sql::column("d", "ID", PhysicalType::Int, false).aliased("id"),
                Sql::column("d", "seq", PhysicalType::Int, false).aliased("seq"),
            ]);
            select.from = Some(From::aliased(RelationRef::Table("raw".into()), "d"));
            select
                .clauses
                .push(relation::Clause::Where(vec![problem.clone()]));
            let query = select.query();
            relation::print_for(&[], &query, Dialect::Snowflake)?;
            Ok::<_, CoreError>(output(
                &db,
                &relation::print_for(&[], &query, Dialect::Sqlite)?,
            ))
        };
        assert_eq!(failures("ENCODED")?, [(1, Some(1)), (2, Some(1))]);
        assert_eq!(failures("OBSERVED")?, [(3, Some(1)), (4, Some(1))]);
        Ok(())
    })
}

#[test]
fn incoming_filters_check_both_a_stored_condition_and_its_raw_operands() -> Result<()> {
    model(Binding::Direct, |store, binding, table, _| {
        let mut relation = TestRelation::new(store, binding, table)?;
        let predicate = relation
            .equations
            .iter()
            .find(|eq| eq.label == "COPY")
            .unwrap()
            .target;
        relation.conditions = vec![predicate];
        let filters = incoming_filters(store, &relation, &|name| {
            let carrier = match name {
                "RAW_VERSION" => PhysicalType::Int,
                "RAW_STATUS" => PhysicalType::Text,
                "COPY" => PhysicalType::Bool,
                _ => panic!("unexpected field {name}"),
            };
            Ok(Sql::column("d", name, carrier, true))
        })?;
        let problems = Sql::predicates(false, true, filters.into_iter().map(|(bad, _)| bad));
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_VERSION, RAW_STATUS, COPY);
             INSERT INTO raw VALUES (1,1,'paid',1), (2,2,'paid',0), (3,2,'open',1),
             (4,NULL,'open',1), (5,2,'paid',NULL);",
        )
        .unwrap();
        assert_eq!(
            evaluate(&db, "raw", problems)?,
            [
                (1, Some(1)),
                (2, Some(1)),
                (3, Some(0)),
                (4, Some(1)),
                (5, Some(1))
            ]
        );
        Ok(())
    })
}

#[test]
fn an_unrepresented_filter_does_not_hide_recoverable_filters() -> Result<()> {
    model(Binding::OnlyCopy, |store, binding, table, _| {
        let mut relation = TestRelation::new(store, binding, table)?;
        let predicate = relation
            .equations
            .iter()
            .find(|eq| eq.label == "COPY")
            .unwrap()
            .target;
        // The individual conditions are version >= 2 (no local evidence)
        // and status in {'paid','open'} (a direct scalar column).
        relation.conditions =
            crate::semantic_plan::subject::cells(&store.require_cell(&predicate)?.formula);
        let filters = incoming_filters(store, &relation, &|name| {
            assert_eq!(name, "RAW_STATUS");
            Ok(Sql::column("d", name, PhysicalType::Text, true))
        })?;
        assert_eq!(filters.len(), 1);
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE raw(ID, RAW_STATUS);
             INSERT INTO raw VALUES (1,'paid'), (2,'draft');",
        )
        .unwrap();
        assert_eq!(
            evaluate(&db, "raw", filters[0].0.clone())?,
            [(1, Some(0)), (2, Some(1))]
        );
        Ok(())
    })
}

#[test]
fn incomplete_filter_recovers_shared_conjuncts_once_but_never_splits_or() -> Result<()> {
    use crate::interrupt::{cancel_after, WorkCounters, WorkKind};
    use crate::storage::{
        cell_operation::{Argument, Datum, Method, Operation},
        CellFormula, CellInput,
    };

    model(Binding::OnlyCopy, |store, binding, table, _| {
        let relation = TestRelation::new(store, binding, table)?;
        let mut cells = cells_for(store)?;
        let (mut rows, _) = rows_with_carriers(&mut cells, &relation, RowSource::Incoming)?;
        let predicate = relation
            .equations
            .iter()
            .find(|eq| eq.label == "COPY")
            .unwrap()
            .target;
        let vertex = store.require_cell(&predicate)?;
        let operands = crate::semantic_plan::subject::cells(&vertex.formula);
        let disjunction = rows.cells.put(CellFormula {
            operation: Operation::Call {
                method: Method::Or,
                arguments: vec![Argument::Input(1)],
            },
            inputs: vertex.formula.inputs.clone(),
        })?;
        let impossible = rows.cells.put(CellFormula {
            operation: Operation::Call {
                method: Method::And,
                arguments: vec![Argument::Scalar(Datum::Boolean(false))],
            },
            inputs: vec![CellInput::Cell(operands[0])],
        })?;

        const DEPTH: u64 = 20;
        let mut nested = predicate;
        for _ in 0..DEPTH {
            nested = rows.cells.put(CellFormula {
                operation: Operation::Call {
                    method: Method::And,
                    arguments: vec![Argument::Input(1)],
                },
                inputs: vec![CellInput::Cell(nested); 2],
            })?;
        }

        // Exclude the COPY slot. Only the second operand (status) is
        // observable. A missing version cannot disprove the disjunction.
        let recover = |rows: &mut TestRows<'_, '_>, roots: &[CellId]| {
            let inputs = relation
                .equations
                .iter()
                .filter(|eq| eq.label == "RAW_STATUS");
            rows.with_deriver(inputs, roots, |deriver, rows, values| {
                deriver.filter_tests(roots, rows, &values)
            })
        };
        let expected = recover(&mut rows, &operands)?;
        assert_eq!(expected.len(), 1);
        assert!(recover(&mut rows, &[disjunction])?.is_empty());
        let never = rows.literal(&Datum::Boolean(false))?;
        assert_eq!(
            recover(&mut rows, &[impossible])?,
            std::collections::BTreeSet::from([never])
        );

        let counters = WorkCounters::default();
        let _scope = counters.enter();
        assert_eq!(
            cancel_after(20_000, || recover(&mut rows, &[nested]))?,
            expected
        );
        let pairs = counters.count(WorkKind::RecoveryPairs);
        assert!(pairs > 0 && pairs <= 64 * DEPTH, "{pairs} term comparisons");
        Ok(())
    })
}
