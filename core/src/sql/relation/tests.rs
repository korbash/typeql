use super::*;

#[test]
fn identical_lookups_share_one_alias_and_keep_both_values() {
    let mut select = Select::new(vec![
        Sql::logical_column("first", "label"),
        Sql::logical_column("second", "count"),
    ]);
    select.from = Some(From::aliased(RelationRef::Cte("source".into()), "s"));
    for alias in ["first", "second"] {
        select.joins.push(JoinClause::equal(
            RelationRef::Cte("target".into()),
            alias,
            Sql::logical_column("s", "key"),
            "id",
        ));
    }
    let (_, sql) = simplify_sources(Vec::new(), select.query());
    let sql = sql.to_string();
    assert_eq!(sql.matches("LEFT JOIN").count(), 1, "{sql}");
    assert!(sql.contains(r#""first"."label""#), "{sql}");
    assert!(sql.contains(r#""first"."count""#), "{sql}");
}

#[test]
fn projection_and_filter_share_equal_aggregate_output() {
    let sum = Sql::call(Call::Sum, [Sql::logical_column("row", "quantity")]).group_aggregate();
    let mut totals = Select::new(vec![sum.clone().aliased("value"), sum.aliased("filter")]);
    totals.from = Some(From::aliased(RelationRef::Table("sales".into()), "row"));
    let mut select = Select::new(vec![Sql::logical_column("m", "value").aliased("sum")]);
    select.from = Some(From::aliased(RelationRef::Cte("totals".into()), "m"));
    select.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Greater,
        Sql::logical_column("m", "filter"),
        Sql::int(0),
        false,
    )]));
    let (ctes, output) = simplify_sources(vec![("totals".into(), totals.query())], select.query());
    let mut requests = HashMap::new();
    let mut distinct_inputs = DistinctInputs::default();
    let output = output
        .retain_outputs(&Columns::All, &mut requests, &mut distinct_inputs)
        .to_string();
    let needed = requests.remove("totals").unwrap();
    let totals = ctes[0].1.retain_outputs(&needed, &mut requests, &mut distinct_inputs);
    assert!(output.contains(r#"WHERE "m"."value" > 0"#), "{output}");
    assert_eq!(totals.to_string().matches("SUM(").count(), 1, "{totals}");
}

#[test]
fn a_fallible_conversion_is_guarded_where_each_input_is_evaluated() {
    use crate::sql::scalar::selected_payload;

    let raw = Sql::column("src", "payload", PhysicalType::Variant, true);
    let selected = Sql::column("src", "selected", PhysicalType::Bool, true);
    let guarded_key = selected_payload(&raw, PhysicalType::Int, selected).unwrap();
    let mut select = Select::new(vec![
        Sql::window(
            Some(Window::RowNumber),
            vec![],
            vec![guarded_key.clone()],
            vec![],
            false,
        )
        .aliased("row_number"),
        Sql::logical_column("dst", "key").aliased("match"),
    ]);
    select.from = Some(From::aliased(RelationRef::Table("input".into()), "src"));
    select.joins.push(JoinClause::equal(
        RelationRef::Table("details".into()),
        "dst",
        guarded_key.clone(),
        "key",
    ));
    select
        .clauses
        .push(Clause::Where(vec![guarded_key.clone().is_null(true)]));
    select.clauses.push(Clause::Group(vec![guarded_key]));
    let query = print(&[], &select.query()).unwrap();
    let checked_arm = |line: &str| {
        line.find("CASE WHEN ")
            .zip(line.find("THEN CAST("))
            .is_some_and(|(guard, cast)| guard < cast)
            && line.contains(" AS NUMBER(38,0)) END")
    };
    let key = query
        .lines()
        .find(|line| checked_arm(line) && line.contains(r#" AS "k"#))
        .and_then(|line| line.rsplit_once(" AS "))
        .map(|(_, name)| name.trim_end_matches(','))
        .expect(&query);
    let join = query
        .lines()
        .find(|line| line.contains("JOIN \"details\""))
        .expect(&query);
    assert!(join.contains(key), "{query}");
    for prefix in ["PARTITION BY ", "WHERE (", "GROUP BY "] {
        let reader = query.lines().find_map(|line| line.split_once(prefix));
        assert!(reader.is_some_and(|(_, reader)| reader.contains(key)), "{query}");
    }
    assert_eq!(query.matches("CAST(").count(), 1, "{query}");
    assert!(!query.contains("TRY_"), "{query}");
}
