//! A new release slot reads the deliveries accepted by the open one again.
//! Compare the two readings before any reader sees the new slot. Neither
//! needs the other's model: both are relations with the columns of their
//! published definitions.
use super::checks::count;
use super::*;
use typeql_protocol::refresh::Address;

/// One row per kind of difference: its name, the number of states and the
/// first delivery with one. Keys and values never leave the warehouse.
pub(crate) fn differences(
    old: (&Address, &Definition),
    new: (&Address, &Definition),
    last: u64,
) -> Result<String> {
    let history = |d: &Definition| d.history.clone().ok_or("missing published history contract");
    let (before, after) = (history(old.1)?, history(new.1)?);
    if !new.1.rereads(old.1) {
        return Err("incomparable history definitions".into());
    }
    relation::with_interning(|| {
        let before_rows = rows(old, None)?;
        let after_rows = rows(new, Some((&after.batch_id, last)))?;
        let side = |alias, d: &Definition, name: &str| -> Result<Option<Sql>> {
            let slot = d.slots.iter().find(|s| s.name == name);
            slot.map(|s| Ok(col(alias, name, carrier(&s.ty)?))).transpose()
        };
        let batch = |alias, name: &str| col(alias, name, P::Int);
        let mut problems = vec![
            (
                batch("n", &after.batch_id).is_null(false),
                Sql::text("an accepted revision is not read"),
            ),
            (
                batch("b", &before.batch_id).is_null(false),
                Sql::text("a revision that was not accepted is read"),
            ),
        ];
        let mut names = vec![&before.version];
        for slot in old.1.slots.iter().chain(&new.1.slots) {
            // The generation names the input, which is the same.
            if slot.name != before.generation && !names.contains(&&slot.name) {
                names.push(&slot.name);
            }
        }
        for name in names {
            let bad = match (side("b", old.1, name)?, side("n", new.1, name)?) {
                (Some(b), Some(n)) => different(b, n),
                (Some(only), None) | (None, Some(only)) => exists(only),
                (None, None) => continue,
            };
            let text = if *name == before.version {
                "another branch".to_owned()
            } else {
                format!("another value for {name}")
            };
            problems.push((bad, Sql::text(text)));
        }
        let mut compared = read(
            "before",
            "b",
            vec![Sql::native(
                NativeOp::Coalesce,
                [batch("b", &before.batch_id), batch("n", &after.batch_id)],
            )
            .aliased("batch")],
        );
        compared.joins.push(JoinClause::Full {
            target: From::aliased(RelationRef::Cte("after".into()), "n"),
            keys: old
                .1
                .key
                .iter()
                .map(|name| {
                    Ok(JoinKey {
                        probe: side("b", old.1, name)?.ok_or("missing history key")?,
                        column: name.clone(),
                        null_safe: false,
                    })
                })
                .collect::<Result<_>>()?,
        });
        let ctes = [
            ("before".into(), before_rows),
            ("after".into(), after_rows),
            ("different".into(), checks::violation(compared, problems)),
        ];
        let kind = col("d", "violation", P::Text);
        let mut summary = read(
            "different",
            "d",
            vec![
                kind.clone().aliased("violation"),
                count().aliased("states"),
                Sql::call(Call::Min, [col("d", "batch", P::Int)])
                    .group_aggregate()
                    .aliased("batch"),
            ],
        );
        summary.clauses.push(Clause::Group(vec![kind.clone()]));
        summary.clauses.push(Clause::Order(vec![kind]));
        Ok(relation::print_for(&ctes, &summary.query(), Dialect::Snowflake)?)
    })
}

fn rows((address, d): (&Address, &Definition), prefix: Option<(&str, u64)>) -> Result<Query> {
    let output = d
        .slots
        .iter()
        .map(|s| Ok(col("r", &s.name, carrier(&s.ty)?).aliased(&s.name)))
        .collect::<Result<_>>()?;
    let mut select = Select::new(output);
    select.from = Some(From::aliased(RelationRef::Table(address.scan()), "r"));
    if let Some((batch, last)) = prefix {
        select.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::LessEqual,
            col("r", batch, P::Int),
            Sql::int(last),
            false,
        )]));
    }
    Ok(select.query())
}

fn carrier(ty: &str) -> Result<P> {
    [
        P::Bool,
        P::Int,
        P::Decimal,
        P::Double,
        P::Text,
        P::Date,
        P::Timestamp,
        P::Time,
        P::Variant,
    ]
    .into_iter()
    .find(|p| p.slot_type() == ty)
    .ok_or_else(|| format!("unknown carrier {ty}").into())
}
