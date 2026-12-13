//! Compare several projections of one receiver on the same physical row.
use super::*;
use crate::storage::bindings::equations::Equation;

/// Group the lookup side only. A missing group gives a NULL count on the
/// left join. MIN recovers each identity component for singleton groups;
/// every other cardinality is itself a violation.
pub(in crate::sql) fn lookup(ctes: &mut Ctes, image: &Rows) -> Result<RelationRef> {
    let probe = image.value_at("s")?;
    let mut columns = vec![
        probe.clone().aliased("lookup_value"),
        count().aliased("multiplicity"),
    ];
    columns.extend(image.keys_at("s").into_iter().enumerate().map(|(i, part)| {
        Sql::call(Call::Min, [part])
            .group_aggregate()
            .aliased(&key_name(i))
    }));
    // Lookup uses strict equality. A NULL cannot witness a reference.
    let mut witnesses = select(&image.source, "s", columns);
    witnesses
        .clauses
        .push(Clause::Where(vec![probe.clone().is_null(true)]));
    Ok(cte(ctes, grouped(witnesses, vec![probe])))
}

/// The caller has matched the receiver, domain and ordered key subjects.
/// Different physical sources are fine if the typed identity is shared.
pub(crate) fn reference_consistency(
    store: &Store,
    actual: &TestRelation<'_>,
    keys: &[(&Equation, CellId, &TestRelation<'_>)],
    previous: &scope::Previous,
) -> Result<(String, String)> {
    relation::with_interning(|| {
        Type::with_proof_memo(|| {
            let mut ctes = Vec::new();
            let query = violations(store, &mut ctes, actual, keys)?;
            let query = scope::joined_rows(previous, &mut ctes, query, actual.key.len())?;
            render(&mut ctes, query)
        })
    })
}

pub(in crate::sql) fn violations(
    store: &Store,
    ctes: &mut Ctes,
    actual: &TestRelation<'_>,
    keys: &[(&Equation, CellId, &TestRelation<'_>)],
) -> Result<Query> {
    if keys.len() < 2 {
        return Err(absent("для сверки нужны хотя бы два ключа одной ссылки"));
    }
    let mut slots = Vec::new();
    for (slot, _, _) in keys {
        if !actual.scalar(slot)? {
            return Err(absent(
                "ключ ссылки не имеет независимого скалярного представления",
            ));
        }
        slots.push(slot.label.as_str());
    }
    let (observed, _) = read(
        store,
        ctes,
        actual,
        Some(Projection::Probes(&slots)),
        None,
        &[],
    )?;
    let mut row = observed.keys_at("a");
    if row.len() != actual.key.len() + keys.len() {
        return Err(CoreError::Internal("missing reference probes".into()));
    }
    let probes = row.split_off(actual.key.len());
    let mut columns = labeled(&row);
    columns.extend(
        probes
            .iter()
            .enumerate()
            .map(|(i, probe)| probe.clone().aliased(&format!("probe_{i}"))),
    );
    let mut query = select(&observed.source, "a", columns);
    let mut first: Option<(Rows, String)> = None;
    let mut valid = Vec::new();
    for (i, ((_, key, target), probe)) in keys.iter().zip(&probes).enumerate() {
        // A catalog's ordinal is not a column. Use the first selected
        // injective metric as shared identity within that same catalog.
        // The lookup below checks its multiplicity too, before accepting
        // any row, so a duplicate cannot masquerade as agreement.
        let projection = if matches!(
            target.representation.storage,
            crate::storage::bindings::Storage::Finite { .. }
        ) {
            if target.binding != keys[0].2.binding {
                return Err(absent("нет общего каталога для сравнения ключей ссылки"));
            }
            Projection::Value {
                key: Some(keys[0].1),
                path: std::slice::from_ref(key),
            }
        } else {
            Projection::Identity(*key)
        };
        let (image, _) = read(store, ctes, target, Some(projection), None, &[])?;
        if image.keys.is_empty() {
            return Err(absent("нет общего ключа для сравнения фактов ссылки"));
        }
        if image.value_at("s")?.physical() != probe.physical() {
            return Err(absent("несовместимые типы ссылки и её образа"));
        }
        let alias = format!("target_{i}");
        query.joins.push(JoinClause::equal(
            lookup(ctes, &image)?,
            &alias,
            probe.clone(),
            "lookup_value",
        ));
        // Ordinary equality would yield UNKNOWN for a missing group, hiding
        // the violation under NOT. Nullable tuple components compare as values.
        valid.push(Sql::compare(
            Binary::NullSafe,
            cardinality(&alias),
            Sql::int(1),
            true,
        ));
        if let Some((base, base_alias)) = &first {
            base.compatible(&image)?;
            for (j, (_, kind)) in image.keys.iter().enumerate() {
                let part = |name| Sql::column(name, &key_name(j), *kind, true);
                valid.push(Sql::compare(
                    Binary::NullSafe,
                    part(base_alias.as_str()),
                    part(&alias),
                    true,
                ));
            }
        } else {
            first = Some((image, alias));
        }
    }
    // A wholly absent reference is consistent. A partial one fails the
    // cardinality check because the lookup never matches a NULL probe.
    query.clauses.push(Clause::Where(vec![
        Sql::predicates(
            false,
            true,
            probes.into_iter().map(|probe| probe.is_null(true)),
        ),
        Sql::unary(Unary::Not, Sql::predicates(true, true, valid), false),
    ]));
    Ok(query.query())
}
