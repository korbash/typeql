//! Restrict latest rows to touched inverse values. Resolve winners before
//! restricting their branch or payload, even when the winner is deleted.
use super::*;

#[cfg(test)]
mod tests;

pub(super) fn inverse_rows(
    ctes: &mut crosschecks::Ctes,
    sql: Dialect,
    archive: &Archive,
    columns: &[Column],
    tag: &Column,
    version: i64,
    nullable: &BTreeMap<String, bool>,
) -> RelationRef {
    // Only a new pair can collide with another state. Probe the complete
    // post-append population on its branch, including nullable tuple roles.
    let values = group_keys(
        RelationRef::Table(sql.stage(Stage::Changed(&archive.address))),
        columns,
        count().aliased("n"),
        Some(Sql::binary(
            Operator::Equal,
            read("s", tag),
            Sql::int(version),
            true,
        )),
    );
    ctes.push(("new_values".into(), values));
    let mut select = Select::new(
        columns
            .iter()
            .chain([tag])
            .map(|c| read("r", c).aliased(&c.0))
            .collect(),
    );
    select.from = Some(From::aliased(
        RelationRef::Table(sql.stage(Stage::Latest(&archive.address))),
        "r",
    ));
    // Ordinary equality lets Snowflake use its search access path. Nullable
    // tuple components must retain null-safe equality.
    select.joins.push(JoinClause::Equal {
        target: From::aliased(RelationRef::Cte("new_values".into()), "w"),
        keys: keys("r", columns)
            .into_iter()
            .zip(columns)
            .map(|(key, (name, _))| JoinKey {
                null_safe: nullable.get(name).copied().unwrap_or(true),
                ..key
            })
            .collect(),
        inner: true,
    });
    ctes.push(("matches".into(), select.query()));
    RelationRef::Cte("matches".into())
}
