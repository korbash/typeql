use super::*;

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
