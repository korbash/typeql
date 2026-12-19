use super::*;
use crate::{
    sql::fact_predicate::{history_violations, HistoryCheck},
    statistics::{CheckKind, HistoryInput, Unit},
    storage::bindings::constraints::{identity, scan},
    CoreError,
};
use typeql_protocol::refresh::HistoryContract;

pub(crate) struct Claim {
    pub kind: CheckKind,
    pub unit: Unit,
    pub guarantee: String,
    pub queries: (String, String),
}

fn field(table: &TestRelation<'_>, name: &str) -> Result<Field> {
    let declared = table.columns.get(name).ok_or_else(|| {
        CoreError::UnavailableReference(format!(
            "нет колонки {name} для независимой сверки истории"
        ))
    })?;
    if declared.has_product_type() {
        return Ok((name.into(), PhysicalType::Variant));
    }
    let (wide, read) = untrusted_type(declared)?;
    if read != crate::data_tests::ReadAs::Carrier {
        return Err(CoreError::UnavailableReference(format!(
            "неизвестен скалярный тип {name}"
        )));
    }
    Ok((name.into(), PhysicalType::logical(&wide)?))
}

fn fields(table: &TestRelation<'_>, names: &[String]) -> Result<Vec<Field>> {
    names.iter().map(|name| field(table, name)).collect()
}

fn physical_rows(table: &TestRelation<'_>, key: &[String]) -> Result<Rows> {
    Ok(Rows {
        source: RelationRef::Table(identity(table.representation)?),
        keys: fields(table, key)?,
        value: None,
    })
}

fn claim(
    ctes: &Ctes,
    query: Query,
    kind: CheckKind,
    unit: Unit,
    guarantee: String,
) -> Result<Claim> {
    Ok(Claim {
        kind,
        unit,
        guarantee,
        queries: crosschecks::render(&mut ctes.clone(), query)?,
    })
}

fn compare(
    table: &TestRelation<'_>,
    ctes: &Ctes,
    actual: &Rows,
    expected: &Rows,
    kind: CheckKind,
    description: String,
    previous: &scope::Previous,
) -> Result<Claim> {
    let mut ctes = ctes.clone();
    let copy = |rows: &Rows| Rows {
        source: rows.source.clone(),
        keys: rows.keys.clone(),
        value: rows.value.clone(),
    };
    let mut observed = copy(actual);
    let mut required = copy(expected);
    scope::comparison(
        previous,
        &mut ctes,
        &mut observed,
        &mut required,
        &[],
        false,
    )?;
    let (bad, unit) = if observed.value.is_some() {
        // The expected side is the managed history or its registered
        // delivery. Its product slots are native in the Snowflake profile.
        let product = actual.value.as_ref().and_then(|(name, _)| {
            let dtype = table.columns.get(name)?;
            dtype.has_product_type().then_some((dtype, [
                table.documents.get(name).copied(),
                Some(crate::model::DocumentStorage::Variant),
            ]))
        });
        (
            crosschecks::compare_values(
                &mut ctes,
                &observed,
                &required,
                None,
                &[],
                product,
            )?,
            Unit::Facts,
        )
    } else {
        (
            crosschecks::coverage(&mut ctes, &observed, &required, false)?,
            Unit::Keys,
        )
    };
    claim(&ctes, bad, kind, unit, description)
}

fn row_checks(
    store: &Store,
    table: &TestRelation<'_>,
    contract: &HistoryContract,
    ctes: &Ctes,
    rows: &Rows,
    incoming: bool,
) -> Result<Vec<Claim>> {
    let target = if incoming {
        "поставка"
    } else {
        "история"
    };
    let mut checks = vec![];
    let physical = |name: &str| -> Result<Sql> { Ok(column("h", &field(table, name)?)) };
    for (bad, kind, description) in history_violations(store, table, contract, incoming, physical)?
    {
        let kind = match kind {
            HistoryCheck::Version => CheckKind::FactVersion,
            HistoryCheck::Type => CheckKind::ValueType,
            HistoryCheck::When => CheckKind::When,
            HistoryCheck::Required => CheckKind::NotNull,
        };
        let mut query = select(&rows.source, project(&rows.keys, "h"));
        query.clauses.push(Clause::Where(vec![bad]));
        checks.push(claim(
            ctes,
            query.query(),
            kind,
            Unit::Rows,
            format!("{target}, {description}"),
        )?);
    }
    Ok(checks)
}

pub(crate) fn accepted(
    store: &Store,
    table: &TestRelation<'_>,
    contract: &HistoryContract,
) -> Result<Vec<Claim>> {
    relation::with_interning(|| {
        let mut rows = physical_rows(table, std::slice::from_ref(&contract.key))?;
        rows.keys.push(field(table, &contract.revision)?);
        let mut ctes = vec![];
        let mut checks = row_checks(store, table, contract, &ctes, &rows, false)?;
        let duplicates = repeated(&mut ctes, &rows);
        checks.push(claim(
            &ctes,
            duplicates,
            CheckKind::HistoryState,
            Unit::Keys,
            "Каждая пара полного ID и ревизии встречается в истории один раз".into(),
        )?);
        Ok(checks)
    })
}

/// Every branch contributes a bag of deliveries. Raw and accepted rows share
/// the same physical names only after applying the registry's slot mapping.
pub(crate) fn deliveries(
    store: &Store,
    table: &TestRelation<'_>,
    contract: &HistoryContract,
    inputs: &[&HistoryInput],
) -> Result<Vec<Claim>> {
    relation::with_interning(|| {
        let mut actual = physical_rows(table, std::slice::from_ref(&contract.key))?;
        actual.keys.push(field(table, &contract.revision)?);
        let all = fields(table, &table.columns.keys().cloned().collect::<Vec<_>>())?;
        let fingerprints =
            crate::storage::bindings::history::fingerprints(store, table.representation)?;
        let role = |name: &str, canonical: &str| {
            name == canonical
                || fingerprints
                    .get(name)
                    .is_some_and(|id| Some(id) == fingerprints.get(canonical))
        };
        let mut ctes = vec![];
        let mut parts = vec![];
        let mut counts = vec![];
        for input in inputs {
            for delivery in &input.registry.batches {
                for part in &delivery.parts {
                    crate::interrupt::check()?;
                    let format = &input.registry.formats[&part.schema_version];
                    let table_name = scan(&format.address.database, &format.address.table);
                    let mut projection = Vec::new();
                    let batch_id = Sql::column("h", "_batch_id", PhysicalType::Int, true);
                    for (name, ty) in &all {
                        let value = if role(name, &contract.version) {
                            if part.version == 0 {
                                crate::sql::typed_null(*ty)
                            } else {
                                Sql::int(part.version)
                            }
                        } else if role(name, &contract.batch_id) {
                            batch_id.clone()
                        } else if role(name, &contract.generation) {
                            Sql::text(&input.source.generation)
                        } else if role(name, &contract.revision) {
                            Sql::column("h", &contract.revision, *ty, true)
                        } else if role(name, &contract.key) {
                            let key = &contract.key;
                            let raw = format
                                .columns
                                .get(key)
                                .ok_or("missing history key mapping")?;
                            Sql::column("h", raw, *ty, true)
                        } else if let Some(raw) = format.columns.get(name) {
                            Sql::column("h", raw, *ty, true)
                        } else {
                            crate::sql::typed_null(*ty)
                        };
                        projection.push(value.aliased(name));
                    }
                    let mut rows = select(&RelationRef::Table(table_name), projection);
                    rows.clauses.push(Clause::Where(vec![Sql::binary(
                        Operator::Equal,
                        batch_id,
                        Sql::int(delivery.batch_id),
                        false,
                    )]));
                    let source = stage(&mut ctes, rows.query());
                    parts.push(select(&source, project(&all, "h")).query());
                    counts.push(
                        select(
                            &source,
                            vec![
                                Sql::int(delivery.batch_id).aliased("delivery"),
                                Sql::int(part.version).aliased("branch"),
                                Sql::int(part.rows).aliased("required"),
                                Sql::call(Call::Count, [Sql::int(1)])
                                    .group_aggregate()
                                    .aliased("observed"),
                            ],
                        )
                        .query(),
                    );
                }
            }
        }
        if parts.is_empty() {
            // No raw table contributed any rows. Compare the managed population with the empty relation.
            let mut empty = Select::new(
                all.iter()
                    .map(|(name, ty)| crate::sql::typed_null(*ty).aliased(name))
                    .collect(),
            );
            empty.clauses.push(Clause::Where(vec![Sql::bool(false)]));
            parts.push(empty.query());
            counts.push(
                Select::new(
                    ["delivery", "branch", "required", "observed"]
                        .map(|n| Sql::int(0).aliased(n))
                        .to_vec(),
                )
                .query(),
            );
        }
        let count = stage(&mut ctes, Query::union(counts, true));
        let names =
            ["delivery", "branch", "required", "observed"].map(|s| (s.into(), PhysicalType::Int));
        let mut bad = select(&count, project(&names, "h"));
        bad.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::NotEqual,
            column("h", &names[2]),
            column("h", &names[3]),
            false,
        )]));
        let mut checks = vec![claim(
            &ctes,
            bad.query(),
            CheckKind::HistoryPart,
            Unit::Groups,
            "Число физических строк каждой части совпадает с реестром".into(),
        )?];
        let mut registry = vec![];
        let mismatch = catalog_mismatches(
            &mut registry,
            identity(table.representation)?,
            inputs.iter().flat_map(|i| {
                i.registry
                    .batches
                    .iter()
                    .map(move |b| (i.source.generation.as_str(), b))
            }),
        )?;
        checks.push(claim(
            &registry, mismatch, CheckKind::HistoryPart, Unit::Groups,
            "Закреплённый реестр охватывает весь каталог поставок с точным временем, поколением и признаком breaking".into(),
        )?);
        let raw = Rows {
            source: stage(&mut ctes, Query::union(parts, true)),
            keys: actual.keys.clone(),
            value: None,
        };
        checks.extend(row_checks(store, table, contract, &ctes, &raw, true)?);
        let mut expected = raw;
        let conflicts = repeated(&mut ctes, &expected);
        checks.push(claim(
            &ctes,
            conflicts,
            CheckKind::HistoryConflict,
            Unit::Keys,
            "Во всех поставках пара ID и ревизии встречается ровно один раз".into(),
        )?);
        let full = scope::Previous::default();
        checks.push(compare(
            table,
            &ctes,
            &actual,
            &expected,
            CheckKind::Coverage,
            "История содержит каждое принятое состояние ровно один раз и только его".into(),
            &full,
        )?);
        for value in all.iter().filter(|f| !actual.keys.contains(f)) {
            expected.value = Some(value.clone());
            actual.value = Some(value.clone());
            let kind = if role(&value.0, &contract.batch_id) || role(&value.0, &contract.generation)
            {
                CheckKind::HistoryBatch
            } else {
                CheckKind::StoredFormula
            };
            checks.push(compare(
                table,
                &ctes,
                &actual,
                &expected,
                kind,
                format!("{} совпадает со значением в поставке состояния", value.0),
                &full,
            )?);
        }
        Ok(checks)
    })
}

/// The key mapping was resolved by logical role, never by column spelling.
/// The materialized side keeps all physical copies, even invalid ones.
pub(crate) fn snapshot(
    table: &TestRelation<'_>,
    base: &TestRelation<'_>,
    contract: &HistoryContract,
    keys: &[String],
    values: &[(String, String)],
    current: bool,
    previous: &scope::Previous,
) -> Result<Vec<Claim>> {
    relation::with_interning(|| {
        let mut ctes = vec![];
        let mut observed = physical_rows(table, keys)?;
        let states = physical_rows(base, std::slice::from_ref(&contract.key))?;
        let revision = field(base, &contract.revision)?;
        let version = field(base, &contract.version)?;
        let mut expected = Rows {
            source: states.source.clone(),
            keys: states.keys.clone(),
            value: None,
        };
        let mut columns = observed.keys.clone();
        let mut payload = vec![];
        for (left, right) in values {
            columns.push(field(table, left)?);
            let target = field(base, right)?;
            if !payload.contains(&target) {
                payload.push(target);
            }
        }
        observed.source = stage(
            &mut ctes,
            select(&observed.source, project(&columns, "h")).query(),
        );
        expected.source = image(
            &mut ctes,
            &states,
            &revision,
            current.then_some((&version, &payload)),
        );
        let (kind, description) = if current {
            (CheckKind::Current, "По одному живому факту на ключ с максимальной ревизией среди всех ветвей, включая Deleted")
        } else {
            (
                CheckKind::Image,
                "По одному известному ключу на ID всех состояний, включая Deleted",
            )
        };
        let mut checks = vec![compare(
            table,
            &ctes,
            &observed,
            &expected,
            kind,
            description.into(),
            previous,
        )?];
        for (left, right) in values {
            observed.value = Some(field(table, left)?);
            expected.value = Some(field(base, right)?);
            checks.push(compare(
                table,
                &ctes,
                &observed,
                &expected,
                CheckKind::StoredFormula,
                format!("{left} совпадает с {right} на максимальной ревизии"),
                previous,
            )?);
        }
        Ok(checks)
    })
}

/// A history reference includes a revision. A deletion invalidates
/// references to current, never those to known keys or earlier states.
pub(crate) fn reference(
    table: &TestRelation<'_>,
    probes: &[String],
    base: &TestRelation<'_>,
    contract: &HistoryContract,
    kind: crate::history::Kind,
    previous: &scope::Previous,
) -> Result<Claim> {
    use crate::history::Kind;
    relation::with_interning(|| {
        let mut ctes = vec![];
        let observed = physical_rows(table, &table.key)?;
        let mut states = physical_rows(base, std::slice::from_ref(&contract.key))?;
        let revision = field(base, &contract.revision)?;
        let version = field(base, &contract.version)?;
        if kind == Kind::History {
            states.keys.push(revision.clone());
        }
        let target = image(
            &mut ctes,
            &states,
            &revision,
            (kind == Kind::Current).then_some((&version, &[])),
        );
        let probes = fields(table, probes)?;
        if probes
            .iter()
            .map(|f| f.1)
            .ne(states.keys.iter().map(|f| f.1))
            || probes.is_empty()
        {
            return Err(CoreError::UnavailableReference(
                "для проверки ссылки необходимы все роли ключа".into(),
            ));
        }
        let mut projection = project(&observed.keys, "h");
        projection.extend(project(&probes, "h"));
        let mut rows = select(&observed.source, projection);
        rows.joins.push(JoinClause::keys(
            target,
            "linked",
            probes
                .iter()
                .zip(&states.keys)
                .map(|(probe, key)| JoinKey {
                    probe: column("h", probe),
                    column: key.0.clone(),
                    null_safe: false,
                })
                .collect(),
        ));
        rows.clauses.push(Clause::Where(vec![
            Sql::predicates(
                false,
                true,
                probes.iter().map(|f| column("h", f).is_null(true)),
            ),
            column("linked", &states.keys[0]).is_null(false),
        ]));
        let bad = scope::joined_rows(previous, &mut ctes, rows.query(), observed.keys.len())?;
        let population = match kind {
            Kind::Current => "живых ключей",
            Kind::History => "состояний",
            _ => "известных ключей",
        };
        let names = probes
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        claim(
            &ctes,
            bad,
            CheckKind::Reference,
            Unit::Rows,
            format!(
                "({names}) входит в образ {population} {}",
                base.representation.name
            ),
        )
    })
}

pub(crate) fn key_columns(
    table: &TestRelation<'_>,
    contract: &HistoryContract,
    count: bool,
) -> Result<Vec<ResultColumn>> {
    let names = [contract.key.clone(), contract.revision.clone()];
    let mut columns = vec![];
    for (name, ty) in fields(table, &names)? {
        let kind = match ty {
            PhysicalType::Bool => ResultColumnType::Bool,
            PhysicalType::Int => ResultColumnType::Integer,
            PhysicalType::Decimal => ResultColumnType::Number,
            PhysicalType::Double => ResultColumnType::Double,
            PhysicalType::Text => ResultColumnType::String,
            PhysicalType::Date => ResultColumnType::Day,
            PhysicalType::Timestamp => ResultColumnType::DateTime,
            PhysicalType::Time => ResultColumnType::Time,
            PhysicalType::Variant => ResultColumnType::Variant,
        };
        columns.push(ResultColumn {
            name,
            kind,
            nullable: true,
        });
    }
    if count {
        columns.push(ResultColumn {
            name: free_name("multiplicity", &names),
            kind: ResultColumnType::Integer,
            nullable: false,
        });
    }
    Ok(columns)
}
