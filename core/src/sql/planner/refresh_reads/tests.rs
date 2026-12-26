use super::*;
use crate::sql::relation::{Clause, JoinClause};
use crate::storage::{
    bindings::Contract,
    cell_operation::{Argument, Datum, Method, Operation, TableKey},
    CellInput,
};
use serde_json::json;

/// Real publications, including two names for one of the scans.
pub(in crate::sql) fn model(
    check: impl FnOnce(&Store, CellId, BTreeMap<String, CellId>) -> Result<()>,
) -> Result<()> {
    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("refresh")?;
    let location = json!({"path":"fixture.lua","line":1});
    let number = json!({"$typeql_builtin":"Number"});
    let string = json!({"$typeql_builtin":"String"});
    let integer = json!({"$typeql_refinement":number,"predicate":"integer"});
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
    let mut records = vec![
        json!({"kind":"namespace","ref":"@typeql:ns","name":"dwh","location":location}),
        json!({"kind":"dimension","ref":"@typeql:d","namespace":"shop","name":"Deal","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":integer}}},"location":location}),
    ];
    for (name, dtype) in [
        ("buyer", &integer),
        ("amount", &number),
        ("status", &string),
    ] {
        records.push(json!({"kind":"field","ref":format!("@typeql:{name}"),"domain":"@typeql:d",
          "namespace":"shop","name":name,"returns":dtype,"location":location}));
    }
    let key = crate::storage::CellNameKey::base_key(
        &crate::semantic_plan::identity::NominalDeclKey {
            namespace: "shop".into(), name: "Deal".into(),
        },
    )?;
    for (publication, table) in [
        ("a", "RESULT"),
        ("alias", "RESULT"),
        ("b", "CHILD"),
        ("c", "SOURCE"),
    ] {
        records.push(
            json!({"kind":"export","ref":format!("@typeql:table_{publication}"),
            "namespace":"@typeql:ns","name":publication,"location":location,
            "table":{"domain":"@typeql:d","storage":{"kind":"table","entries":{
                "s:database":{"value":"main"},"s:table":{"value":table}}},
              "columns":[
                {"name":"ID","value":{"reference":{"$typeql_name":key}}},
                {"name":"BUYER","value":{"reference":"@typeql:buyer"}},
                {"name":"AMOUNT","value":{"reference":"@typeql:amount"}},
                {"name":"STATUS","value":{"reference":"@typeql:status"}}
              ],"scope":{}}}),
        );
    }
    engine.name_facts(
        serde_json::from_value(json!({"builtins":builtins,"records":records})).unwrap(),
        false,
    )?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(crate::Transaction::Commit)?;
    engine.with(|| {
        crate::context::with(|context| {
            let store = &context.store;
            let source = store
                .physical_bindings()?
                .into_iter()
                .find_map(|(_, record)| match record.contract {
                    Contract::Representation(source) => Some(source),
                    _ => None,
                })
                .unwrap();
            let root = source.domain.cell(store)?;
            let formulas = source
                .equations(store)?
                .into_iter()
                .map(|slot| (slot.label, slot.target))
                .collect();
            relation::with_interning(|| check(store, root, formulas))
        })
    })
}

pub(in crate::sql) fn reads() -> RefreshReads {
    RefreshReads {
        dependencies: BTreeMap::from([
            ("main.child".into(), vec!["main.indirect".into()]),
            ("MAIN.INDIRECT".into(), vec!["main.RESULT".into()]),
            ("main.RESULT".into(), vec!["main.CHILD".into()]),
        ]),
        ..RefreshReads::new("main.result".into(), Dialect::Sqlite)
    }
}

#[test]
fn quoted_snowflake_names_can_differ_only_in_case() -> Result<()> {
    let mut reads = reads();
    assert!(!Independent::new(&reads)?.allows("main.CHILD"));
    reads.dialect = Dialect::Snowflake;
    let bound = Independent::new(&reads)?;
    assert!(!bound.allows("main.result"));
    assert!(bound.allows("main.RESULT"));
    assert!(bound.allows("main.CHILD"));
    Ok(())
}

#[test]
fn history_registry_is_an_observation_of_the_owner_on_both_sides() -> Result<()> {
    relation::with_interning(|| {
        let mut registry = Select::new(vec![Sql::int(1)]);
        registry.from = Some(From::aliased(RelationRef::Batches("dwh.T".into()), "b"));
        let query = registry.query();
        let mut scans = Vec::new();
        query.visit_tables(&mut |name| scans.push(name.to_owned()));
        assert_eq!(scans, ["dwh.T"]);
        for dialect in [Dialect::Sqlite, Dialect::Snowflake] {
            let previous = query.map_tables(&|_| Some(RelationRef::Table("scratch.before".into())));
            let sql = relation::print_for(&[], &previous, dialect)?;
            assert!(sql.contains(r#""dwh"."T__typeql_batches""#), "{sql}");
        }
        Ok(())
    })
}

#[test]
fn refresh_lag_applies_only_to_the_requested_projection() -> Result<()> {
    model(|store, root, cells| {
        let temporary = LocalCells::new();
        let columns = [("BUYER".into(), cells["BUYER"], PhysicalType::Int)];
        let mut limited = reads();
        limited.max_lag = Some(0);
        assert!(matches!(
            sources(store, &temporary, &root, &columns, &limited),
            Err(CoreError::UnavailableReference(_))
        ));
        assert_eq!(
            sources(store, &temporary, &root, &columns, &reads())?,
            ["main.SOURCE"]
        );
        Ok(())
    })
}

#[test]
fn excludes_physical_aliases_and_indirect_cycles_before_selecting_and_pinning() -> Result<()> {
    model(|store, root, cells| {
        let mut reads = reads();
        let mut temporary = LocalCells::new();
        let (id, kind) = identity(store, &mut temporary, &root, &reads)?.expect("nominal identity");
        let columns = [
            ("ID".into(), id, kind),
            ("BUYER".into(), cells["BUYER"], PhysicalType::Int),
        ];
        assert_eq!(
            sources(store, &temporary, &root, &columns, &reads)?,
            ["main.SOURCE"]
        );
        let error = project(
            store,
            &temporary,
            &root,
            &columns,
            &reads,
            None,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(error, CoreError::UnavailableReference(ref message)
            if message.contains("missing refresh input pin for main.SOURCE")));
        let mut all = Vec::new();
        for side in ["snap.old", "snap.new"] {
            let mut snapshot = reads.clone();
            snapshot.pin("main.SOURCE", side)?;
            let mut ctes = Vec::new();
            project(
                store, &temporary, &root, &columns, &snapshot, None, &mut ctes,
            )?;
            for (_, body) in ctes {
                body.visit_tables(&mut |scan| all.push(scan.to_owned()));
            }
        }
        assert_eq!(all, ["snap.old", "snap.new"]);
        reads.pin("main.SOURCE", "main.RESULT")?;
        let error = sources(store, &temporary, &root, &columns, &reads).unwrap_err();
        assert!(
            matches!(error, CoreError::UnavailableReference(ref message)
            if message.contains("main.result") && message.contains("BUYER")),
            "{error}"
        );
        let normal =
            super::super::compile_metrics(store, &root, vec![("BUYER".into(), cells["BUYER"])])?;
        assert!(normal.sql.contains("RESULT"), "{}", normal.sql);
        Ok(())
    })
}

#[test]
fn narrowed_membership_cannot_borrow_the_parent_observation_order() -> Result<()> {
    model(|store, root, fields| {
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        let mut local = LocalCells::new();
        let mut add = |operation, inputs: &[CellId]| -> Result<CellId> {
            let formula = CellFormula {
                operation,
                inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
            };
            Ok(store.temporary_cell(&mut evaluator, &mut local, formula)?.0)
        };
        let subset = add(
            Operation::Dimension {
                declaration: crate::semantic_plan::identity::NominalDeclKey {
                    namespace: "shop".into(),
                    name: "SpecialDeal".into(),
                },
            },
            &[root],
        )?;
        let member = add(
            Operation::Call {
                method: Method::Is,
                arguments: vec![Argument::Dimension(1)],
            },
            &[root, subset],
        )?;
        let filtered = add(
            Operation::Call {
                method: Method::Filter,
                arguments: vec![Argument::Input(1)],
            },
            &[root, member],
        )?;
        let amount = add(
            Operation::Member(Default::default()),
            &[filtered, fields["AMOUNT"]],
        )?;
        let mut fetch = CellOverlay {
            store,
            local: &local,
        };
        let (set, domain) = observation_root(&mut fetch, amount)?.unwrap();
        assert_eq!(set, filtered);
        let source = crate::semantic_plan::source::for_cell(&set, &mut fetch)?;
        let (parent, _) = source.filter().unwrap();
        let original = parent.nominal_domain().unwrap();
        assert_ne!(original, &domain);
        let independent = Independent::new(&reads())?;
        let attempt = independent.attempt(store);
        let (binding, _) = attempt.recovery(parent.address())?.unwrap();
        assert!(stable_order(&attempt, parent, original, &binding)?);
        // The parent still enumerates these rows, but pairing starts
        // with SpecialDeal and can use a different injection.
        assert!(!stable_order(&attempt, &source, &domain, &binding)?);
        Ok(())
    })
}

#[test]
fn restricts_group_members_before_each_aggregate_without_changing_multiplicity() -> Result<()> {
    model(|store, root, fields| {
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        let mut local = LocalCells::new();
        let mut add = |operation, inputs: &[CellId]| -> Result<CellId> {
            let formula = CellFormula {
                operation,
                inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
            };
            Ok(store.temporary_cell(&mut evaluator, &mut local, formula)?.0)
        };
        let by = fields["BUYER"];
        let image = add(Operation::Image, &[by])?;
        let key = add(Operation::PreparedProjection(vec![]), &[image])?;
        let mut columns = vec![("BUYER".into(), key, PhysicalType::Int)];
        for method in [
            Method::Sum,
            Method::Min,
            Method::Max,
            Method::Avg,
            Method::Count,
            Method::Uniq,
        ] {
            let measure = add(
                Operation::Call {
                    method,
                    arguments: vec![Argument::Table(
                        [(TableKey::Name("by".into()), Argument::Input(1))].into(),
                    )],
                },
                &[fields["AMOUNT"], by],
            )?;
            let kind = if matches!(method, Method::Count | Method::Uniq) {
                PhysicalType::Int
            } else {
                PhysicalType::Decimal
            };
            columns.push((method.name().to_owned(), measure, kind));
        }
        // Changing only the amount of a paid deal affects the same
        // buyer's measures over two independent observation populations.
        let predicate = add(
            Operation::Call {
                method: Method::Eq,
                arguments: vec![Argument::Scalar(Datum::String("paid".into()))],
            },
            &[fields["STATUS"]],
        )?;
        let paid = add(
            Operation::Call {
                method: Method::Filter,
                arguments: vec![Argument::Input(1)],
            },
            &[root, predicate],
        )?;
        let paid_amount = add(
            Operation::Member(Default::default()),
            &[paid, fields["AMOUNT"]],
        )?;
        let paid_buyer = add(Operation::Member(Default::default()), &[paid, by])?;
        let paid_sum = add(
            Operation::Call {
                method: Method::Sum,
                arguments: vec![Argument::Table(
                    [(TableKey::Name("by".into()), Argument::Input(1))].into(),
                )],
            },
            &[paid_amount, paid_buyer],
        )?;
        // The slot mask for an amount-only change requests just these
        // sums. A new group, by contrast, must compute all its measures.
        let sums = [
            columns[0].clone(),
            columns[1].clone(),
            ("paid_sum".into(), paid_sum, PhysicalType::Decimal),
        ];
        columns.push(sums[2].clone());
        let candidates = Candidates {
            relation: RelationRef::Table("scratch.changed_buyers".into()),
            keys: vec!["BUYER".into()],
        };
        let mut pinned = reads();
        pinned.pin("main.SOURCE", "main.SOURCE")?;
        for (requested, count) in [(columns.as_slice(), true), (sums.as_slice(), false)] {
            let mut ctes = Vec::new();
            project(
                store,
                &local,
                &image,
                requested,
                &pinned,
                Some(&candidates),
                &mut ctes,
            )?;
            let (_, output) = ctes.pop().unwrap();
            let sql = relation::print(&ctes, &output)?;
            let mut stages = 0;
            for (_, body) in &ctes {
                body.visit_selects(&mut |select| {
                    if select.projection.iter().any(Sql::contains_group_aggregate) {
                        stages += 1;
                        assert!(
                            select.joins.iter().any(|join| matches!(
                                join, JoinClause::Equal { inner: true, keys, .. }
                                    if keys.len() == 1 && keys[0].column == "BUYER" && !keys[0].null_safe
                            )),
                            "{sql}"
                        );
                        assert!(select
                            .clauses
                            .iter()
                            .any(|clause| matches!(clause, Clause::Group(_))));
                    }
                });
            }
            assert_eq!(stages, 2, "{sql}");
            assert!(
                sql.contains("changed_buyers") && sql.contains("SOURCE"),
                "{sql}"
            );
            assert!(sql.contains("SUM("), "{sql}");
            assert_eq!(sql.contains("COUNT("), count, "{sql}");
            assert!(!sql.contains("ORDER BY"), "{sql}");
            let sqlite = relation::print_for(&ctes, &output, Dialect::Sqlite)?;
            // Both sums, plus the average only when all slots are requested.
            assert_eq!(
                sqlite.matches(" ORDER BY ").count(),
                if count { 3 } else { 2 },
                "{sqlite}"
            );
        }
        let demand = source_columns(store, &local, &image, &columns, &pinned)?;
        assert_eq!(
            demand.numeric_choices,
            BTreeSet::from(["min".into(), "max".into()])
        );
        pinned.dialect = Dialect::Snowflake;
        let mut ctes = Vec::new();
        project(store, &local, &image, &columns, &pinned, None, &mut ctes)?;
        let (_, output) = ctes.pop().unwrap();
        let sql = relation::print_for(&ctes, &output, Dialect::Sqlite)?;
        assert!(!sql.contains("ORDER BY"), "{sql}");
        Ok(())
    })
}

#[test]
fn reductions_without_an_observation_key_expand_only_their_consumers() {
    use relation::{Call, NativeOp, ValueOp};
    relation::with_interning(|| {
        let value = Sql::column("s", "amount", PhysicalType::Decimal, true);
        let key = Sql::column("s", "id", PhysicalType::Int, false);
        let order = Sql::value(ValueOp::Order { nulls_last: true }, [key]);
        let select = Select::new(vec![
            Sql::call(Call::Sum, [value.clone()])
                .group_aggregate()
                .aliased("sum"),
            Sql::call(Call::Avg, [value.clone()])
                .group_aggregate()
                .aliased("avg"),
            Sql::call(Call::Count, [value.clone()])
                .group_aggregate()
                .aliased("count"),
            Sql::native(NativeOp::OrderedAggregate(Call::Sum), [value, order])
                .group_aggregate()
                .aliased("ordered"),
        ]);
        let mut choices = BTreeSet::new();
        numeric_choices(&select, &BTreeMap::new(), &mut choices);
        assert_eq!(choices, BTreeSet::from(["sum".into(), "avg".into()]));
    });
}

#[test]
fn pinned_ctes_cannot_hide_a_late_target_scan() -> Result<()> {
    relation::with_interning(|| {
        let mut ctes = Vec::new();
        let mut source = RelationRef::Table("main.CHILD".into());
        for _ in 0..2 {
            let mut select = Select::new(vec![Sql::int(1).aliased("id")]);
            select.from = Some(From::aliased(source, "s"));
            source = append(&mut ctes, select.query());
        }
        let independent = Independent::new(&reads())?;
        assert!(check_pin(&source, &ctes, &independent).is_err());
        Ok(())
    })
}

#[test]
fn candidate_keys_filter_completed_windows_and_match_null_roles() -> Result<()> {
    relation::with_interning(|| {
        let keys = Candidates {
            relation: RelationRef::Table("scratch.changed_pairs".into()),
            keys: vec!["a".into(), "b".into()],
        };
        let col = |key| Sql::column("s", key, PhysicalType::Int, true);
        let window = Sql::window(
            Some(crate::formula::Window::RowNumber),
            vec![],
            vec![col("a")],
            vec![col("b")],
            false,
        );
        let mut select = Select::new(vec![
            col("a").aliased("a"),
            col("b").aliased("b"),
            window.aliased("rank"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("main.SOURCE".into()), "s"));
        let query = select.query();
        let columns =
            ["a", "b", "rank"].map(|name| (name.into(), CellId::fixture(name), PhysicalType::Int));
        let mut ctes = Vec::new();
        let input = restrict::keys(&mut ctes, &keys, &columns, |_| Ok(true))?;
        let output = restrict::apply(&mut ctes, 1, query.clone(), &input, &columns)?;
        assert_eq!(ctes[1].1, query);
        output.visit_selects(&mut |select| {
            assert!(matches!(select.joins.as_slice(),
                [JoinClause::Equal { keys, inner: true, .. }] if keys.len() == 2 && keys.iter().all(|key| key.null_safe)
            ));
        });
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "ATTACH ':memory:' AS scratch;
             CREATE TABLE scratch.changed_pairs(a,b);
             INSERT INTO scratch.changed_pairs VALUES (NULL,2),(NULL,2);
             CREATE TABLE SOURCE(a,b);
             INSERT INTO SOURCE VALUES (NULL,1),(NULL,2),(1,2);",
        )
        .unwrap();
        let sql = relation::print_for(&ctes, &output, relation::Dialect::Sqlite)?;
        // The NULL role still matches. Neither filtering nor duplicated
        // candidates may change the window's rank or repeat its rows.
        let ranks = db
            .prepare(&sql)
            .unwrap()
            .query_map([], |row| row.get::<_, i64>(2))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(ranks, [2]);
        Ok(())
    })
}
