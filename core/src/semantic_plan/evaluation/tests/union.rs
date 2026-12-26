use super::*;
fn dimension(cells: &mut Cells, dtype: &Type) -> CellId {
    let f = CellFormula {
        operation: crate::storage::cell_operation::Operation::fixture(
            "fixture-union-dimension".into(),
            crate::storage::cell_operation::Datum::from(json!(dtype)),
        ),
        inputs: vec![],
    };
    insert(
        cells,
        f,
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: Some(Source::Nominal {
                    domain: dtype.clone(),
                }),
            },
            StaticType::Set(dtype.clone()),
        )
        .unwrap(),
    )
}
fn union(e: &mut Evaluator, cells: &mut Cells, parts: &[CellId]) -> CellId {
    let f = CellFormula {
        operation: crate::storage::cell_operation::Operation::OneOf,
        inputs: parts.iter().cloned().map(CellInput::Cell).collect(),
    };
    let value = evaluate(e, &f, cells);
    insert(cells, f, value)
}
#[test]
fn independent_history_domains_do_not_compare_every_pair_of_variants() {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, _) = setup();
    let measured = |size| {
        let mut cells = Cells::new();
        let mut fields = Vec::new();
        let mut evaluator = Evaluator::new(&types).unwrap();
        for i in 0..size {
            let family = NominalDeclKey {
                namespace: "sensor".into(),
                name: format!("Stream{i}"),
            };
            let root = Type::Base(BaseIdentity::Declared(family.clone()));
            let variants = ["branch:1", "branch:deleted"].map(|role| {
                Type::family_member(
                    family.clone(),
                    crate::history::role(&family, role),
                    root.clone(),
                )
            });
            let dtype = Type::join_parts(variants.into_iter().collect()).unwrap();
            let source = dimension(&mut cells, &dtype);
            fields.push(constant(&mut cells, &source, &dtype, &types["Integer"], i));
        }
        let mut check = |fields: &[CellId]| {
            evaluator.check_metric_domains(
                &"sensor".into(),
                "reading",
                fields.iter(),
                &mut |id: &CellId| Ok(cells[id].clone()),
            )
        };
        let (result, work) = crate::interrupt::measured_work(|| check(&fields));
        result.unwrap();
        fields.push(fields[0]);
        assert!(check(&fields)
            .unwrap_err()
            .to_string()
            .contains("duplicate export"));
        work
    };
    let small = measured(12);
    let large = measured(48);
    assert!(
        large <= 5 * small + 16,
        "work for 12 and 48 histories: {small}, {large}"
    );
}

#[test]
fn union_preserves_disjoint_nominal_facts_and_deduplicates_type_without_new_base() {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, a) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let b = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: "Other".into(),
    }));
    let ai = dimension(&mut cells, &a);
    let bi = dimension(&mut cells, &b);
    let ab = union(&mut e, &mut cells, &[ai.clone(), bi.clone(), ai.clone()]);
    let ba = union(&mut e, &mut cells, &[bi.clone(), ai.clone()]);
    assert_ne!(ab, ba);
    assert_eq!(cells[&ab].1.type_id(), cells[&ba].1.type_id());
    let aa = union(&mut e, &mut cells, &[ai.clone(), ai.clone()]);
    assert_eq!(cells[&aa].1.type_id(), cells[&ai].1.type_id());
    let ak = a.clone();
    let bk = b.clone();
    assert!(ak.disjoint(&bk).unwrap());
    let StaticType::Set(dtype) = cells[&ab].1.r#type.clone() else {
        panic!("union set")
    };
    let entry = super::dates::scalar(&mut cells, &ab, &dtype, &types["Number"], json!(1), false);
    let graph=sql_fixture::dimension(&cells, &entry, "value",|_,_|serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":"id"}]})).unwrap()).unwrap();
    let sql = graph.sql;
    // A and B are disjoint parts; A listed twice adds no facts, so the
    // union has two parts.
    assert_eq!(sql.matches("UNION ALL").count(), 1, "{sql}");
    assert!(
        !sql.contains("base:") && !sql.contains("ARRAY_CONSTRUCT"),
        "{sql}"
    );
    cells[&ab].1.validate_inputs(&cells[&ab].0).unwrap();
}
#[test]
fn metric_union_uses_defined_input_facts_and_keeps_falsy_values() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = dimension(&mut cells, &item);
    for (name, value) in [
        ("Bool", json!(false)),
        ("Number", json!(0)),
        ("String", json!("")),
    ] {
        let metric = super::dates::scalar(&mut cells, &rows, &item, &types[name], value, false);
        let result = union(&mut e, &mut cells, &[metric.clone(), metric]);
        assert_eq!(cells[&result].1.type_id(), cells[&rows].1.type_id());
        assert!(
            matches!(&cells[&result].1.value,Value::Set{source:Some(Source::Union(parts)),..} if parts.iter().all(|part|matches!(part,Source::Filter{..})))
        );
    }
    let metric = super::dates::scalar(&mut cells, &rows, &item, &types["Null"], Json::Null, true);
    let result = union(&mut e, &mut cells, &[metric.clone(), metric]);
    let StaticType::Set(dtype) = &cells[&result].1.r#type else {
        panic!("dimension")
    };
    let key = dtype.clone();
    assert!(key.is_empty().unwrap());
}

#[test]
fn overlapping_filtered_unions_keep_one_fact_including_nullable_predicates() -> Result<()> {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = dimension(&mut cells, &item);
    let boolean = types["Bool"].union(&types["Null"])?;
    let mut parts = Vec::new();
    for field in ["p", "q"] {
        let condition = application::field(&mut cells, &rows, &item, &boolean, field, false, true);
        parts.push(filtered(&mut cells, rows, condition)?);
    }
    let nested = union(&mut evaluator, &mut cells, &parts);
    let joined = union(&mut evaluator, &mut cells, &[parts[1], nested, parts[0]]);
    let id = application::field(
        &mut cells,
        &rows,
        &item,
        &types["Integer"],
        "id",
        true,
        false,
    );
    let entry = union_id(&mut cells, id, Source::Input(joined), joined);
    let query = sql_fixture::dimension(&cells, &entry, "value", |_, _| {
        serde_json::from_value(json!({
            "tag":"table", "table":"main.events", "identity":"id",
            "schema":[
                {"name":"id","kind":"number","physical":"id"},
                {"name":"p","kind":"boolean","physical":"p","nullable":true},
                {"name":"q","kind":"boolean","physical":"q","nullable":true}
            ]
        }))
        .unwrap()
    })?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE events(id, p, q);
        INSERT INTO events VALUES (1,1,1),(2,NULL,1),(3,1,NULL),(4,NULL,NULL),(5,0,0);",
    )
    .unwrap();
    assert_eq!(selected_ids(&db, &query.sql), [1, 2, 3], "{}", query.sql);
    assert!(!query.sql.contains("UNION"), "{}", query.sql);
    Ok(())
}

fn union_id(cells: &mut Cells, id: CellId, source: Source, population: CellId) -> CellId {
    let (mut formula, mut value) = cells[&id].clone();
    formula.operation = Operation::fixture(
        "union id".into(),
        cell_operation::Datum::from(json!(source.population_key().unwrap())),
    );
    formula.inputs = vec![CellInput::Cell(population), CellInput::Cell(id)];
    let Value::Metric(plan) = &mut value.value else {
        panic!("id field")
    };
    plan.source = source;
    plan.expression = Expr::Input(id);
    insert(cells, formula, value)
}

fn selected_ids(db: &rusqlite::Connection, sql: &str) -> Vec<i64> {
    let mut ids = db
        .prepare(sql)
        .unwrap_or_else(|error| panic!("{error} in {sql}"))
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    ids.sort_unstable();
    ids
}

#[test]
fn wide_union_predicate_runs_on_sqlite() -> Result<()> {
    use crate::interrupt::measured_plan;
    let (types, item) = setup();
    let mut cells = Cells::new();
    let rows = dimension(&mut cells, &item);
    let id = application::field(
        &mut cells,
        &rows,
        &item,
        &types["Integer"],
        "id",
        true,
        false,
    );
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE events(id); INSERT INTO events VALUES (0),(1),(10),(900);")
        .unwrap();
    for width in [100, 200, 400, 800] {
        let parts = (1..=width)
            .map(|literal| Source::Filter {
                input: Box::new(Source::Input(rows)),
                proof: None,
                predicate: Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Compare {
                        operator: Operator::Equal,
                        left: Expr::Input(id),
                        right: Expr::Node(Box::new(Expression {
                            meta: Metadata::default(),
                            kind: ExpressionKind::Literal {
                                value: literal.into(),
                            },
                        })),
                    },
                })),
            })
            .collect();
        let entry = union_id(&mut cells, id, Source::Union(parts), rows);
        let (query, steps) = measured_plan(|| {
            sql_fixture::dimension(&cells, &entry, "value", |_, _| {
                serde_json::from_value(json!({
                    "tag":"table", "table":"main.events", "identity":"id",
                    "schema":[{"name":"id","kind":"number","physical":"id"}]
                }))
                .unwrap()
            })
        });
        let query = query?;
        let ids = selected_ids(&db, &query.sql);
        assert_eq!(ids, [1, 10]);
        let words = query.sql.split_whitespace().count();
        eprintln!(
            "filters={width}, planner steps={steps}, words={words}, rows={}",
            ids.len()
        );
        assert!(words < 20 * width as usize);
    }
    Ok(())
}

#[test]
fn repeated_binary_union_roles_measure_input_work_separately_from_output() -> Result<()> {
    use crate::interrupt::{WorkCounters, WorkKind};
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, left) = setup();
    let right = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: "Other".into(),
    }));
    let mut e = Evaluator::new(&types)?;
    for width in [2, 3, 4] {
        let mut cells = Cells::new();
        let a = dimension(&mut cells, &left);
        let b = dimension(&mut cells, &right);
        let pair = union(&mut e, &mut cells, &[a, b]);
        let formula = CellFormula {
            operation: Operation::SetExpression {
                operator: crate::lua_boundary::SetOperator::NamedProduct,
                fields: (0..width).map(|i| format!("role{i}")).collect(),
            },
            inputs: vec![CellInput::Cell(pair); width],
        };
        let product = evaluate(&mut e, &formula, &cells);
        let StaticType::Set(product_type) = product.r#type.clone() else {
            panic!("product")
        };
        let product = insert(&mut cells, formula, product);
        let entry = dates::scalar(
            &mut cells,
            &product,
            &product_type,
            &types["Integer"],
            json!(1),
            false,
        );
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        let query = sql_fixture::dimension(&cells, &entry, "value", |_, domain| {
            let table = if domain == &left { "main.a" } else { "main.b" };
            serde_json::from_value(json!({
                "tag":"table", "table":table, "identity":"id",
                "schema":[{"name":"id","kind":"number","physical":"id"}]
            }))
            .unwrap()
        })?;
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE a(id); INSERT INTO a VALUES (1);
                          CREATE TABLE b(id); INSERT INTO b VALUES (1);",
        )
        .unwrap();
        let rows = db
            .prepare(&query.sql)
            .unwrap()
            .query_map([], |_| Ok(()))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(rows.len(), 1 << width, "{}", query.sql);
        let visits = counters.count(WorkKind::SourceRecipes);
        eprintln!(
            "roles={width}, source recipes={visits}, rows={}",
            rows.len()
        );
        assert!(visits < 200 * width as u64);
    }
    Ok(())
}
fn filtered(cells: &mut Cells, rows: CellId, condition: CellId) -> Result<CellId> {
    let StaticType::Set(dtype) = cells[&rows].1.r#type.clone() else {
        panic!("filter input")
    };
    let formula = CellFormula {
        operation: Operation::fixture("union filter".into(), Default::default()),
        inputs: vec![CellInput::Cell(rows), CellInput::Cell(condition)],
    };
    let value = Value::Set {
        plan: SetPlan::Static(dtype.clone()),
        source: Some(Source::Filter {
            input: Box::new(Source::Input(rows)),
            predicate: Expr::Input(condition),
            proof: None,
        }),
    };
    Ok(insert(
        cells,
        formula,
        Completed::new(value, StaticType::Set(dtype))?,
    ))
}

/// Named and prepared sets hold a transparent input reference.
fn aliased_set(cells: &mut Cells, rows: CellId) -> Result<CellId> {
    let StaticType::Set(dtype) = cells[&rows].1.r#type.clone() else {
        panic!("alias")
    };
    let formula = CellFormula {
        operation: Operation::fixture("named union".into(), Default::default()),
        inputs: vec![CellInput::Cell(rows)],
    };
    let value = Value::Set {
        plan: SetPlan::Static(dtype.clone()),
        source: Some(Source::Input(rows)),
    };
    Ok(insert(
        cells,
        formula,
        Completed::new(value, StaticType::Set(dtype))?,
    ))
}

fn other_root(i: usize) -> Type {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: format!("Other{i}"),
    }))
}

fn row_sql(cells: &mut Cells, rows: CellId, a: &Type) -> Result<String> {
    let StaticType::Set(dtype) = cells[&rows].1.r#type.clone() else {
        panic!("rows")
    };
    let entry = dates::scalar(cells, &rows, &dtype, &setup().0["Integer"], json!(1), false);
    let query = sql_fixture::dimension(cells, &entry, "value", |_, domain| {
        let table = if domain == a { "main.a" } else { "main.b" };
        serde_json::from_value(json!({
            "tag":"table", "table":table, "identity":"id",
            "schema":[
                {"name":"id","kind":"number","physical":"id"},
                {"name":"p","kind":"boolean","physical":"p"},
                {"name":"r","kind":"boolean","physical":"r"}
            ]
        }))
        .unwrap()
    })?;
    Ok(query.sql)
}

#[test]
fn overlapping_union_keeps_inner_filter_of_each_alternative() -> Result<()> {
    // one_of(one_of(A:filter(p), B):filter(q), A:filter(r)).
    // A row outside p is new even if q holds there.
    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let a = dimension(&mut cells, &item);
    let b = dimension(&mut cells, &other_root(0));
    let p = application::field(&mut cells, &a, &item, &types["Bool"], "p", false, false);
    let r = application::field(&mut cells, &a, &item, &types["Bool"], "r", false, false);
    let ap = filtered(&mut cells, a, p)?;
    let ar = filtered(&mut cells, a, r)?;
    let ab = union(&mut e, &mut cells, &[ap, b]);
    let StaticType::Set(dtype) = cells[&ab].1.r#type.clone() else {
        panic!("union")
    };
    let q = dates::scalar(&mut cells, &ab, &dtype, &types["Bool"], json!(true), false);
    let abq = filtered(&mut cells, ab, q)?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE a(id, p, r);
        INSERT INTO a VALUES (1,1,1),(2,0,1),(3,1,0),(4,0,0);
        CREATE TABLE b(id, p, r); INSERT INTO b VALUES (1,0,0);",
    )
    .unwrap();
    for parts in [[abq, ar], [ar, abq]] {
        let joined = union(&mut e, &mut cells, &parts);
        let sql = row_sql(&mut cells, joined, &item)?;
        assert_eq!(selected_ids(&db, &sql), vec![1; 4], "{sql}");
    }
    Ok(())
}

#[test]
fn overlapping_products_keep_the_role_of_operand_filters() -> Result<()> {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let a = dimension(&mut cells, &item);
    let p = application::field(&mut cells, &a, &item, &types["Bool"], "p", false, false);
    let ap = filtered(&mut cells, a, p)?;
    let mut products = Vec::new();
    for pair in [[a, ap], [ap, a]] {
        let formula = CellFormula {
            operation: Operation::SetExpression {
                operator: crate::lua_boundary::SetOperator::Product,
                fields: vec![],
            },
            inputs: pair.into_iter().map(CellInput::Cell).collect(),
        };
        let product = evaluate(&mut e, &formula, &cells);
        products.push(insert(&mut cells, formula, product));
    }
    let joined = union(&mut e, &mut cells, &products);
    let sql = row_sql(&mut cells, joined, &item)?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE a(id, p); INSERT INTO a VALUES (1,1),(2,0);")
        .unwrap();
    // (1,1) occurs once; (1,2) and (2,1) are distinct.
    assert_eq!(selected_ids(&db, &sql), vec![1; 3], "{sql}");
    Ok(())
}

#[test]
fn product_union_keeps_role_names_and_nominal_domains_with_identical_keys() -> Result<()> {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let a = dimension(&mut cells, &item);
    let b = dimension(&mut cells, &other_root(0));
    let p = application::field(&mut cells, &a, &item, &types["Bool"], "p", false, false);
    let ap = filtered(&mut cells, a, p)?;
    let mut products = Vec::new();
    // The last input overlaps the first. Neither changing a role's name
    // nor switching its root can identify the other tuples with it.
    for (role, left, right) in [
        ("buyer", a, a),
        ("buyer", b, a),
        ("buyer", a, b),
        ("other", a, a),
        ("buyer", ap, a),
    ] {
        let formula = CellFormula {
            operation: Operation::SetExpression {
                operator: crate::lua_boundary::SetOperator::NamedProduct,
                fields: vec![role.into(), "seller".into()],
            },
            inputs: vec![CellInput::Cell(left), CellInput::Cell(right)],
        };
        let product = evaluate(&mut e, &formula, &cells);
        products.push(insert(&mut cells, formula, product));
    }
    let joined = union(&mut e, &mut cells, &products);
    let sql = row_sql(&mut cells, joined, &item)?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE a(id, p); INSERT INTO a VALUES (1,1);
        CREATE TABLE b(id); INSERT INTO b VALUES (1);",
    )
    .unwrap();
    assert_eq!(selected_ids(&db, &sql), vec![1; 4], "{sql}");
    Ok(())
}

#[test]
fn stored_child_of_a_nested_union_supplies_its_parents_metric() -> Result<()> {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let a = dimension(&mut cells, &item);
    let b = dimension(&mut cells, &other_root(1));
    let c = dimension(&mut cells, &other_root(2));
    let d = dimension(&mut cells, &other_root(3));
    let ab = union(&mut e, &mut cells, &[a, b]);
    let abc = union(&mut e, &mut cells, &[ab, c]);
    let named = aliased_set(&mut cells, abc)?;
    let abcd = union(&mut e, &mut cells, &[named, d]);
    let StaticType::Set(dtype) = cells[&abc].1.r#type.clone() else {
        panic!("union")
    };
    let marker = dates::scalar(&mut cells, &abc, &dtype, &types["Integer"], json!(7), false);
    let store = crate::storage::Store::memory()?;
    sql_fixture::stage(&store, &abcd, &cells)?;
    sql_fixture::stage(&store, &marker, &cells)?;
    // Neither A nor B is readable separately. AB is one stored leaf.
    for (target, table) in [(ab, "main.ab"), (c, "main.c"), (d, "main.d")] {
        let StaticType::Set(domain) = &cells[&target].1.r#type else {
            panic!("table domain")
        };
        sql_fixture::bind(
            &store,
            &cells,
            domain,
            target,
            serde_json::from_value(json!({
                "tag":"table", "table":table, "identity":"id",
                "schema":[{"name":"id","kind":"number","physical":"id"}]
            }))
            .unwrap(),
        )?;
    }
    let query =
        crate::sql::planner::compile_metrics(&store, &abcd, vec![("marker".into(), marker)])?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE ab(id); INSERT INTO ab VALUES (1),(2);
        CREATE TABLE c(id); INSERT INTO c VALUES (1);
        CREATE TABLE d(id); INSERT INTO d VALUES (1);",
    )
    .unwrap();
    let mut values = db
        .prepare(&query.sql)
        .unwrap()
        .query_map([], |row| row.get::<_, Option<i64>>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    values.sort_unstable();
    assert_eq!(values, [None, Some(7), Some(7), Some(7)], "{}", query.sql);
    Ok(())
}

#[test]
fn nested_disjoint_unions_do_not_cache_every_prefix() -> Result<()> {
    use crate::interrupt::{WorkCounters, WorkKind};
    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE a(id); INSERT INTO a VALUES (1);
        CREATE TABLE b(id); INSERT INTO b VALUES (1);",
    )
    .unwrap();
    for n in [8, 16, 32, 64] {
        let mut cells = Cells::new();
        let mut joined = dimension(&mut cells, &item);
        for i in 1..n {
            let other = dimension(&mut cells, &other_root(i));
            joined = if i % 2 == 0 {
                union(&mut e, &mut cells, &[joined, other])
            } else {
                let alias = aliased_set(&mut cells, joined)?;
                union(&mut e, &mut cells, &[alias, other, joined])
            };
        }
        let work = WorkCounters::default();
        let _active = work.enter();
        let sql = row_sql(&mut cells, joined, &item)?;
        let scopes = work.count(WorkKind::PopulationScopes);
        let recipes = work.count(WorkKind::SourceRecipes);
        let words = sql.split_whitespace().count();
        eprintln!("roots={n}, source recipes={recipes}, cached scopes={scopes}, words={words}");
        assert_eq!(selected_ids(&db, &sql), vec![1; n], "{sql}");
        assert!(scopes <= 8 * n as u64);
        assert!(words <= 20 * n);
    }
    Ok(())
}

#[test]
fn input_filters_keep_only_boundary_conditions() -> Result<()> {
    use crate::interrupt::{WorkCounters, WorkKind};
    let (types, item) = setup();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE a(id, p, r); INSERT INTO a VALUES (1,1,1),(2,1,0),(3,0,1);")
        .unwrap();
    for depth in [8, 16, 32, 64] {
        let mut cells = Cells::new();
        let a = dimension(&mut cells, &item);
        let p = application::field(&mut cells, &a, &item, &types["Bool"], "p", false, false);
        let r = application::field(&mut cells, &a, &item, &types["Bool"], "r", false, false);
        let mut current = a;
        for i in 0..depth {
            if i % 2 == 1 {
                current = aliased_set(&mut cells, current)?;
            }
            current = filtered(&mut cells, current, [p, r][i % 2])?;
        }
        let work = WorkCounters::default();
        let _active = work.enter();
        let sql = row_sql(&mut cells, current, &item)?;
        let scopes = work.count(WorkKind::PopulationScopes);
        let copies = work.count(WorkKind::PopulationConditions);
        let reads = work.count(WorkKind::RecoveredRowBindings);
        let words = sql.split_whitespace().count();
        eprintln!(
            "depth={depth}, cached scopes={scopes}, copied conditions={copies}, record bindings={reads}, words={words}"
        );
        assert_eq!(selected_ids(&db, &sql), [1], "{sql}");
        assert!(scopes <= 8);
        assert!(copies <= 6 * depth as u64);
        assert!(reads <= 8 * depth as u64);
    }
    Ok(())
}
#[test]
fn shared_filter_prefix_survives_sibling_union_and_its_own_storage() -> Result<()> {
    use crate::interrupt::{measured_plan, WorkCounters, WorkKind};
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types)?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE a(id, p); INSERT INTO a VALUES (1,1),(2,NULL),(3,0),(4,1),(900,1);
        CREATE TABLE stored_prefix AS SELECT * FROM a WHERE p;",
    )
    .unwrap();
    for n in [8, 16, 32, 64] {
        for tails in [1, 2] {
            let mut cells = Cells::new();
            let a = dimension(&mut cells, &item);
            let id =
                application::field(&mut cells, &a, &item, &types["Integer"], "id", true, false);
            let boolean = types["Bool"].union(&types["Null"])?;
            let p = application::field(&mut cells, &a, &item, &boolean, "p", false, true);
            let threshold = |cells: &mut Cells, operator: Operator, value: i64| -> Result<CellId> {
                let formula = CellFormula {
                    operation: Operation::fixture(
                        format!("threshold {operator:?}"),
                        cell_operation::Datum::from(json!(value)),
                    ),
                    inputs: vec![CellInput::Cell(a), CellInput::Cell(id)],
                };
                let plan = MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(a),
                    expression: Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Compare {
                            operator,
                            // Reading a field twice is not itself a dependency
                            // on the filters of the reader.
                            left: Expr::Node(Box::new(Expression {
                                meta: Metadata::default(),
                                kind: ExpressionKind::Binary {
                                    operator: Operator::Add,
                                    left: Expr::Input(id),
                                    right: Expr::Input(id),
                                },
                            })),
                            right: Expr::Node(Box::new(Expression {
                                meta: Metadata::default(),
                                kind: ExpressionKind::Literal {
                                    value: value.into(),
                                },
                            })),
                        },
                    })),
                    properties: Properties { nullable: false },
                    unique: false,
                };
                let dtype = MetricType {
                    domain: item.clone(),
                    result: types["Bool"].clone(),
                };
                Ok(insert(
                    cells,
                    formula,
                    Completed::new(Value::Metric(plan), StaticType::Metric(dtype))?,
                ))
            };
            let mut prefix = filtered(&mut cells, a, p)?;
            for i in 1..n {
                let condition = threshold(&mut cells, Operator::Greater, -i)?;
                prefix = filtered(&mut cells, prefix, condition)?;
            }
            let mut siblings = Vec::new();
            for i in 1..=n {
                let condition = threshold(&mut cells, Operator::LessEqual, 2 * i)?;
                let mut member = filtered(&mut cells, prefix, condition)?;
                if tails == 2 {
                    let lower = threshold(&mut cells, Operator::Greater, 2 * (i - 2))?;
                    member = filtered(&mut cells, member, lower)?;
                }
                siblings.push(member);
            }
            let joined = if tails == 2 {
                let (left, right) = siblings.split_at(siblings.len() / 2);
                let left = union(&mut evaluator, &mut cells, left);
                let right = union(&mut evaluator, &mut cells, right);
                union(&mut evaluator, &mut cells, &[left, right])
            } else {
                union(&mut evaluator, &mut cells, &siblings)
            };
            for (target, table) in [(a, "main.a"), (prefix, "main.stored_prefix")] {
                let store = crate::storage::Store::memory()?;
                sql_fixture::stage(&store, &joined, &cells)?;
                sql_fixture::bind(
                    &store,
                    &cells,
                    &item,
                    target,
                    serde_json::from_value(json!({
                        "tag":"table", "table":table, "identity":"id",
                        "schema":[
                            {"name":"id","kind":"number","physical":"id"},
                            {"name":"p","kind":"boolean","physical":"p","nullable":true}
                        ]
                    }))
                    .unwrap(),
                )?;
                let work = WorkCounters::default();
                let _guard = work.enter();
                let (query, steps) = measured_plan(|| {
                    crate::sql::planner::compile_metrics(&store, &joined, vec![("id".into(), id)])
                });
                let query = query?;
                let walks = work.count(WorkKind::PopulationDemandWalks);
                let copies = work.count(WorkKind::PopulationConditions);
                let words = query.sql.split_whitespace().count();
                eprintln!("prefix={n}, siblings={n}, tails={tails}, table={table}, demand walks={walks}, condition copies={copies}, steps={steps}, words={words}");
                assert_eq!(selected_ids(&db, &query.sql), [1, 4], "{}", query.sql);
                assert!(walks <= 8 * n as u64);
                assert!(copies <= 6 * n as u64);
                assert!(words <= 40 * n as usize);
            }
        }
    }
    Ok(())
}

#[test]
fn history_filter_joins_only_possible_tags_and_keeps_declared_null() -> Result<()> {
    use crate::history::{Domain, Kind as HistoryKind};
    use crate::semantic_plan::identity::{MetricDeclKey, NominalDeclKey};
    let (types, item) = dates::temporal_types();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = &types["Number"];
    let null = &types["Null"];
    let optional = number.union(null)?;
    let version = application::field(&mut cells, &rows, &item, &optional, "version", false, true);
    let amount = application::field(&mut cells, &rows, &item, &optional, "amount", false, true);
    let discount = application::field(&mut cells, &rows, &item, number, "discount", false, false);
    let mut add = |formula: CellFormula| {
        let result = evaluate(&mut evaluator, &formula, &cells);
        insert(&mut cells, formula, result)
    };
    let compare = |subject, method, value| CellFormula {
        operation: Operation::Call {
            method,
            arguments: vec![Syntax::Scalar(Datum::Integer(value))],
        },
        inputs: vec![CellInput::Cell(subject)],
    };
    let modern = add(compare(version, Method::Gte, 2));
    let third = add(compare(version, Method::Eq, 3));
    let positive = add(compare(amount, Method::Gt, 0));
    let negative = add(compare(amount, Method::Lt, 0));
    let declare = |name: &str, declared: CellId, predicate: Option<CellId>| CellFormula {
        operation: Operation::SourceField {
            key: MetricDeclKey {
                namespace: "demo".into(),
                domain: rows,
                name: name.into(),
            },
            fixture_identity: false,
            unique: false,
        },
        inputs: [rows, declared]
            .into_iter()
            .chain(predicate)
            .map(CellInput::Cell)
            .collect(),
    };
    let ty = |dtype: &Type| CellFormula {
        operation: Operation::Set(cell_operation::SetRecipe::Structural(dtype.clone())),
        inputs: vec![],
    };
    let required = add(ty(number));
    let maybe = add(ty(&optional));
    let local = add(declare("amount", required, None));
    let when = add(compare(local, Method::Gt, 0));
    let fee = add(declare("fee", required, Some(when)));
    let memo = add(declare("memo", maybe, Some(when)));
    let modern = filtered(&mut cells, rows, modern)?;
    let third = filtered(&mut cells, rows, third)?;
    let paid = filtered(&mut cells, third, positive)?;
    let free = filtered(&mut cells, third, negative)?;
    let mut schema = Domain {
        cell: rows,
        declaration: rows,
        family: NominalDeclKey {
            namespace: "demo".into(),
            name: "Deal".into(),
        },
        kind: HistoryKind::History,
        id: types["Integer"].clone(),
        revision: types["Integer"].clone(),
        fields: BTreeMap::from([("version".into(), version), ("amount".into(), amount)]),
        branches: BTreeMap::from([
            (1, BTreeMap::new()),
            (2, BTreeMap::from([("discount".into(), discount)])),
            (
                3,
                BTreeMap::from([
                    ("discount".into(), discount),
                    ("amount".into(), local),
                    ("fee".into(), fee),
                    ("memo".into(), memo),
                ]),
            ),
        ]),
        variants: BTreeMap::new(),
        contract: None,
        own_history: None,
        state_key: None,
    };
    let mut read = |schema: &Domain, name| {
        evaluator.history_field_type(schema, name, &mut |id: &CellId| Ok(cells[id].clone()))
    };
    assert!(null.subtype(&read(&schema, "version")?)?);
    schema.kind = HistoryKind::Filtered;
    schema.cell = modern;
    let two = number.literal(&Datum::Integer(2))?;
    let three = number.literal(&Datum::Integer(3))?;
    assert_eq!(read(&schema, "version")?, two.join(&three)?);
    assert_eq!(read(&schema, "discount")?, *number);
    schema.branches.insert(4, BTreeMap::new());
    assert_eq!(read(&schema, "discount")?, optional);
    schema.cell = third;
    assert_eq!(read(&schema, "version")?, three);
    assert_eq!(read(&schema, "fee")?, optional);
    schema.cell = paid;
    assert_eq!(read(&schema, "fee")?, *number);
    assert_eq!(read(&schema, "memo")?, optional);
    schema.cell = free;
    assert_eq!(read(&schema, "fee")?, *null);
    Ok(())
}
