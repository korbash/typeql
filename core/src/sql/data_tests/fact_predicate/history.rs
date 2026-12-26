//! Row-level checks for immutable history states. Even an old revision and
//! every copy of a repeated observation must satisfy the branch contract.
use super::*;
use crate::sql::relation::Binary;
use typeql_protocol::refresh::{HistoryContract, DELETED, ERROR};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum HistoryCheck {
    Version,
    Required,
    Type,
    When,
}

type Violation = (Sql, HistoryCheck, String);

pub(in crate::sql) fn paths(
    store: &Store,
    relation: &TestRelation<'_>,
) -> Result<BTreeMap<String, Vec<String>>> {
    let mut fetch = store.fetch();
    let mut paths = BTreeMap::new();
    for eq in &relation.equations {
        if eq.column.as_ref().is_some_and(|name| name != &eq.label) {
            continue;
        }
        let (_, path) = crate::history::projection(eq.target, &mut fetch)?
            .ok_or_else(|| format!("{}: missing history projection", eq.label))?;
        paths.insert(eq.label.clone(), path);
    }
    Ok(paths)
}

pub(in crate::sql) fn history_violations(
    store: &Store,
    relation: &TestRelation<'_>,
    history: &HistoryContract,
    incoming: bool,
    column: impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<Violation>> {
    let root = relation.representation.domain.cell(store)?;
    let domain =
        crate::history::domain(root, &mut store.fetch())?.ok_or("missing history domain")?;
    let paths = paths(store, relation)?;
    let mut bad = shape(history, &column)?;
    // Two physical copies of one logical projection have to agree even
    // when the field is absent. Neither can serve as the other's mask.
    let mut first = BTreeMap::new();
    for (name, path) in &paths {
        let representative = *first.entry(path).or_insert(name);
        if representative != name {
            let left = column(representative)?;
            let right = column(name)?;
            let dtype = &relation.columns[name];
            let same = if dtype.has_product_type() {
                crate::sql::document::same(
                    left,
                    right,
                    dtype,
                    [
                        relation.documents.get(representative),
                        relation.documents.get(name),
                    ],
                )?
            } else {
                Sql::compare(Binary::SameObservation, left, right, true)
            };
            bad.push((
                Sql::unary(Unary::Not, same, true),
                HistoryCheck::Type,
                format!("inconsistent bindings for {representative} and {name}"),
            ));
        }
    }
    bad.extend(promises(
        store,
        relation,
        incoming,
        &domain.id,
        &domain.branches,
        &paths,
        column(&history.version)?,
        column,
    )?);
    Ok(bad)
}

/// The branch as diagnostics name it.
fn title(tag: i64) -> String {
    let name = crate::history::branch_name(Some(tag));
    if tag == ERROR {
        name
    } else {
        format!("V{name}")
    }
}

/// A stored state of this branch, which is live unless it is an error.
fn on_branch(version: &Sql, tag: i64) -> Sql {
    Sql::compare(Binary::NullSafe, version.clone(), Sql::int(tag), true)
}

pub(in crate::sql) fn shape(
    history: &HistoryContract,
    column: impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<Violation>> {
    let mut bad = Vec::new();
    for name in
        history
            .key
            .iter()
            .chain([&history.revision, &history.generation, &history.batch_id])
    {
        bad.push((
            column(name)?.is_null(false),
            HistoryCheck::Required,
            format!("missing {name}"),
        ));
    }
    bad.push((
        Sql::binary(
            Operator::Less,
            column(&history.batch_id)?,
            Sql::int(1),
            true,
        ),
        HistoryCheck::Required,
        "invalid delivering batch".into(),
    ));
    bad.push((
        Sql::binary(
            Operator::Equal,
            column(&history.generation)?,
            Sql::text(""),
            true,
        ),
        HistoryCheck::Required,
        "missing generation".into(),
    ));
    let version = column(&history.version)?;
    // Only the legacy history protocol stores NULL for deletion. A family's
    // deletion has an ordinary payload and the non-null label -1.
    let mut known = Vec::new();
    let mut payload = std::collections::BTreeSet::<&String>::new();
    for (&tag, fields) in &history.branches {
        if !history.family && tag == DELETED {
            if !fields.is_empty() {
                return Err("Deleted cannot declare a payload".into());
            }
            known.push(version.clone().is_null(false));
        } else {
            known.push(on_branch(&version, tag));
            payload.extend(fields.keys());
        }
    }
    bad.push((
        Sql::unary(Unary::Not, Sql::predicates(false, true, known), true),
        HistoryCheck::Version,
        format!("unknown version for {}", history.version),
    ));
    for name in payload {
        let value = column(name)?;
        let mut allowed = Vec::new();
        let mut required = Vec::new();
        for (&tag, fields) in &history.branches {
            if let Some(&nullable) = fields.get(name) {
                let active = on_branch(&version, tag);
                allowed.push(active.clone());
                if !nullable {
                    required.push(active);
                }
            }
        }
        let outside = Sql::unary(Unary::Not, Sql::predicates(false, true, allowed), true);
        bad.push((
            Sql::predicates(true, true, [outside, value.clone().is_null(true)]),
            HistoryCheck::Required,
            format!("unexpected payload for {name}"),
        ));
        if !required.is_empty() {
            bad.push((
                Sql::predicates(
                    true,
                    true,
                    [Sql::predicates(false, true, required), value.is_null(false)],
                ),
                HistoryCheck::Required,
                format!("missing {name}"),
            ));
        }
    }
    Ok(bad)
}

/// The physical column can be wider than a particular declaration, for
/// example String on V1 but only two status literals on V2. Typecheck the
/// observed column against each declaration on its own branch.
struct Promise<'a> {
    name: &'a str,
    branch: Option<i64>,
    required: bool,
    predicate: Option<CellId>,
    membership: Option<CellId>,
    shared: bool,
}

pub(super) fn refinement(
    rows: &mut TestRows<'_, '_>,
    untrusted: &Untrusted,
    name: &str,
    declared: &Type,
) -> Result<Option<CellId>> {
    let null = Type::builtin(BuiltinKind::Null);
    if untrusted.columns[name]
        .without_null(&null)?
        .subtype(declared)?
    {
        return Ok(None);
    }
    let raw = rows.column_value(name)?;
    membership(rows.cells, raw, declared).map(Some)
}

// Checking a projection against its role type alone loses correlations.
// For (1, 2) | (3, 4), (1, 4) has two valid projections but is not a fact.
enum Components {
    Any(Vec<Self>),
    All(Vec<Self>),
    Null(Sql),
    Present(Sql, Option<CellId>),
}

impl Components {
    fn prepare(
        declared: &Type,
        path: &mut Vec<String>,
        columns: &BTreeMap<Vec<String>, String>,
        column: &impl Fn(&str) -> Result<Sql>,
        refine: &mut impl FnMut(&str, &Type) -> Result<Option<CellId>>,
    ) -> Result<Self> {
        let null = Type::builtin(BuiltinKind::Null);
        let mut allowed = Vec::new();
        if !declared.disjoint(&null)? {
            // An absent tuple has no observed component. Keep this arm
            // separate from a present tuple with individually null roles.
            let missing = columns
                .iter()
                .filter(|(roles, _)| roles.starts_with(path))
                .map(|(_, name)| column(name).map(Self::Null))
                .collect::<Result<Vec<_>>>()?;
            if missing.is_empty() {
                return Err(format!("missing history role {}", path.join(".")).into());
            }
            allowed.push(Self::All(missing));
        }
        if !declared.subtype(&null)? {
            if let Some(name) = columns.get(path) {
                allowed.push(Self::Present(column(name)?, refine(name, declared)?));
            } else {
                let alternatives = declared
                    .product_components(&null)?
                    .ok_or_else(|| format!("missing history role {}", path.join(".")))?;
                for fields in alternatives {
                    let mut required = Vec::new();
                    for field in fields {
                        path.push(field.name);
                        required.push(Self::prepare(&field.dtype, path, columns, column, refine)?);
                        path.pop();
                    }
                    allowed.push(Self::All(required));
                }
            }
        }
        Ok(Self::Any(allowed))
    }

    fn valid(&self, sql: &BTreeMap<CellId, Sql>) -> Sql {
        match self {
            Self::Any(items) | Self::All(items) => Sql::predicates(
                matches!(self, Self::All(_)),
                true,
                items.iter().map(|item| item.valid(sql)),
            ),
            Self::Null(value) => value.clone().is_null(false),
            Self::Present(value, check) => Sql::predicates(
                true,
                true,
                std::iter::once(value.clone().is_null(true))
                    .chain(check.iter().map(|id| sql[id].clone())),
            ),
        }
    }
}

struct Product {
    name: String,
    branch: Option<i64>,
    condition: Option<CellId>,
    components: Components,
}

// A nullable reference is absent only when its entire physical key is
// absent. A state also needs its revision. Membership in the target set
// remains a separate check, independent of delivery order.
fn reference_key(target: &crate::history::Domain, nullable: bool) -> Result<Option<Type>> {
    use crate::history::Kind;
    let mut fields = Vec::new();
    if !target.id.is_unit_carrier() {
        fields.push(("id".into(), target.id.clone()));
    }
    if matches!(
        target.kind,
        Kind::History | Kind::Filtered | Kind::Branch(_)
    ) {
        fields.push(("revision".into(), target.revision.clone()));
    }
    if fields.len() < 2 && !target.id.has_product_type() {
        return Ok(None);
    }
    let mut key = Type::named_product(&fields)?;
    if nullable {
        key = key.union(&Type::builtin(BuiltinKind::Null))?;
    }
    Ok(Some(key))
}

#[test]
fn nullable_state_reference_is_all_or_none_including_revision() -> Result<()> {
    use crate::semantic_plan::identity::NominalDeclKey;
    use crate::sql::{
        relation::{self, Dialect, Select},
        PhysicalType,
    };
    relation::with_interning(|| {
        let number = Type::builtin(BuiltinKind::Number);
        let target = crate::history::Domain {
            cell: CellId::fixture("states"),
            declaration: CellId::fixture("source"),
            family: NominalDeclKey {
                namespace: "test".into(),
                name: "items".into(),
            },
            id: Type::named_product(&[("a".into(), number.clone()), ("b".into(), number.clone())])?,
            revision: number,
            kind: crate::history::Kind::History,
            fields: BTreeMap::new(),
            branches: BTreeMap::new(),
            variants: BTreeMap::new(),
            contract: None,
            own_history: None,
            state_key: None,
        };
        let key = reference_key(&target, true)?.unwrap();
        let columns = BTreeMap::from([
            (vec!["item".into(), "id".into(), "a".into()], "a".into()),
            (vec!["item".into(), "id".into(), "b".into()], "b".into()),
            (vec!["item".into(), "revision".into()], "r".into()),
        ]);
        let db = rusqlite::Connection::open_in_memory().unwrap();
        for mask in 0..8 {
            let components = Components::prepare(
                &key,
                &mut vec!["item".into()],
                &columns,
                &|name| {
                    let bit = match name {
                        "a" => 1,
                        "b" => 2,
                        "r" => 4,
                        _ => unreachable!(),
                    };
                    Ok(if mask & bit == 0 {
                        crate::sql::typed_null(PhysicalType::Int)
                    } else {
                        Sql::int(0)
                    })
                },
                &mut |_, _| Ok(None),
            )?;
            let query = Select::new(vec![components.valid(&BTreeMap::new())]).query();
            let sql = relation::print_for(&[], &query, Dialect::Sqlite)?;
            let valid: bool = db.query_row(&sql, [], |row| row.get(0)).unwrap();
            assert_eq!(valid, mask == 0 || mask == 7, "{sql}");
        }
        Ok(())
    })
}

// Keep the branch's declarations as the only possible direct inputs of
// each predicate. In particular a cached copy of the predicate, or the
// projection of another branch, cannot witness it.
pub(super) fn promises(
    store: &Store,
    relation: &TestRelation<'_>,
    incoming: bool,
    id: &Type,
    branches: &BTreeMap<i64, BTreeMap<String, CellId>>,
    paths: &BTreeMap<String, Vec<String>>,
    version: Sql,
    column: impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<Violation>> {
    let source = if incoming {
        RowSource::Incoming
    } else {
        RowSource::Independent
    };
    let mut cells = cells_for(store)?;
    let (mut rows, untrusted) = rows_with_carriers(&mut cells, relation, source)?;
    let null = Type::builtin(BuiltinKind::Null);
    let mut tests = Vec::new();
    // Resolve each logical role to the one actual column. This includes
    // reference components supplied by another key in the same row.
    let mut roles = paths.iter().map(|(name, path)| (name, path.clone(), false)).collect::<Vec<_>>();
    for eq in &relation.equations {
        let Some(column) = eq.column.as_ref().filter(|name| *name != &eq.label) else { continue };
        let (_, path) = crate::history::projection(eq.target, &mut store.fetch())?
            .ok_or("missing shared key projection")?;
        roles.push((column, path, true));
    }
    let columns = roles.iter().map(|(name, path, _)| (path.clone(), (*name).clone())).collect();
    let mut bad = Vec::new();
    let mut products = Vec::new();
    let mut product_tests = Vec::new();
    let mut product = |rows: &mut TestRows<'_, '_>,
                       name: &str,
                       declared: &Type,
                       branch,
                       condition|
     -> Result<()> {
        let components = Components::prepare(
            declared,
            &mut vec![name.into()],
            &columns,
            &column,
            &mut |field, ty| {
                let check = refinement(rows, &untrusted, field, ty)?;
                product_tests.extend(check);
                Ok(check)
            },
        )?;
        product_tests.extend(condition);
        products.push(Product {
            name: name.to_string(),
            branch,
            condition,
            components,
        });
        Ok(())
    };
    // The full ID type can correlate roles of a union of products.
    // Its promise applies to every version, including Deleted.
    if id.has_product_type() {
        product(&mut rows, "id", id, None, None)?;
    }
    for (name, declared) in &relation.columns {
        // A whole product is checked below against the active branch.
        // Its untrusted carrier alone says nothing about the inner roles.
        if declared.has_product_type() {
            continue;
        }
        if let Some(valid) = refinement(&mut rows, &untrusted, name, declared)? {
            tests.push(Promise {
                name,
                branch: None,
                required: false,
                predicate: None,
                membership: Some(valid),
                shared: false,
            });
        }
    }
    let mut fetch = store.fetch();
    for (&tag, fields) in branches {
        let branch = Some(tag);
        let mut operands = Vec::new();
        let mut observed = Vec::new();
        let mut tuples = BTreeMap::new();
        for &(name, ref path, shared) in &roles {
            let Some((head, tail)) = path.split_first() else {
                continue;
            };
            let Some(&field) = fields.get(head) else {
                continue;
            };
            let declaration = store.require_cell(&field)?;
            let target = declaration
                .formula
                .source_declared_type()
                .ok_or("missing branch field type")?;
            let declared = set_type(&store.require_result(&target)?)?;
            let predicate = declaration.formula.source_when();
            let direct = tail.is_empty();
            if direct && predicate.is_none() {
                operands.push(Equation {
                    label: name.clone(),
                    target: field,
                    term: crate::semantic_plan::subject::term(&field, &mut fetch)?,
                    expression: None,
                    column: Some(name.clone()),
                    columns: [name.clone()].into(),
                    result: declared.clone(),
                });
            }
            let reference = if direct {
                None
            } else {
                crate::history::reference(field, &mut fetch)?
            };
            let declared = if let Some(target) = &reference {
                if !tuples.contains_key(head) {
                    if let Some(key) = reference_key(target, !declared.disjoint(&null)?)? {
                        tuples.insert(head, key);
                    }
                }
                declared
            } else {
                if !direct {
                    tuples.insert(head, declared.clone());
                }
                declared
                    .project_roles(tail, &null)?
                    .ok_or("missing history field role")?
            };
            observed.push((name, head, declared, predicate, reference.is_some(), shared));
        }
        for (name, head, declared, predicate, reference, shared) in observed {
            let predicate = predicate
                .map(|condition| -> Result<CellId> {
                    let needed = when_fields(condition, &mut fetch)?;
                    rows.rewrite_with_fields(operands.iter(), &[condition], Some(&needed))?[0]
                        .ok_or_else(|| {
                            CoreError::UnavailableReference(format!(
                                "{}.{name}: no independent inputs for when",
                                title(tag)
                            ))
                        })
                })
                .transpose()?;
            if let Some((head, ty)) = tuples.remove_entry(head) {
                product(&mut rows, head, &ty, branch, predicate)?;
            }
            // A reference uses its full physical key. Every role has the
            // same presence obligation; the key image is checked separately.
            let membership = if !reference && declared.has_product_type() {
                let invalid = crate::sql::document::invalid(
                    column(name)?,
                    &declared,
                    relation.documents.get(name),
                )?;
                bad.push((
                    Sql::predicates(
                        true,
                        true,
                        [on_branch(&version, tag), invalid],
                    ),
                    HistoryCheck::Type,
                    format!("invalid stored product for {}.{name}", title(tag)),
                ));
                None
            } else if !reference
                && !relation.columns[name]
                    .without_null(&null)?
                    .subtype(&declared)?
            {
                refinement(&mut rows, &untrusted, name, &declared)?
            } else {
                None
            };
            // A shared column is still populated outside the reference's
            // domain. Only the logical field is absent there.
            if shared || predicate.is_some() || membership.is_some() {
                tests.push(Promise {
                    name,
                    branch,
                    required: declared.disjoint(&null)?,
                    predicate,
                    membership,
                    shared,
                });
            }
        }
    }
    if tests.is_empty() && products.is_empty() {
        return Ok(bad);
    }
    let expressions = product_tests.into_iter().chain(
        tests
            .iter()
            .flat_map(|t| t.predicate.into_iter().chain(t.membership)),
    );
    let sql = row_scalars(
        store,
        &rows.cells.local,
        rows.read,
        &untrusted,
        expressions,
        &column,
    )?;
    for product in products {
        let mut invalid = Sql::unary(Unary::Not, product.components.valid(&sql), true);
        if let Some(condition) = product.condition {
            invalid = Sql::case([(sql[&condition].clone(), invalid)], Sql::bool(false));
        }
        let mut label = product.name;
        if let Some(tag) = product.branch {
            label = format!("{}.{label}", title(tag));
            invalid = Sql::predicates(true, true, [on_branch(&version, tag), invalid]);
        }
        bad.push((
            invalid,
            HistoryCheck::Type,
            format!("invalid tuple for {label}"),
        ));
    }
    for check in tests {
        let value = column(check.name)?;
        let label = check.branch.map_or_else(
            || check.name.to_string(),
            |tag| format!("{}.{}", title(tag), check.name),
        );
        let scoped = |test: Sql| match check.branch {
            Some(tag) => Sql::predicates(true, true, [on_branch(&version, tag), test]),
            None => test,
        };
        if check.shared {
            if check.required {
                let mut missing = value.is_null(false);
                if let Some(predicate) = check.predicate {
                    missing = Sql::predicates(true, true, [sql[&predicate].clone(), missing]);
                }
                bad.push((scoped(missing), HistoryCheck::Required, format!("missing {label}")));
            }
            continue;
        }
        if let Some(id) = check.predicate {
            bad.push((
                scoped(invalid_when(
                    sql[&id].clone(),
                    value.clone(),
                    None,
                    check.required,
                )),
                HistoryCheck::When,
                format!("condition violated for {label}"),
            ));
        }
        if let Some(id) = check.membership {
            let invalid = Sql::unary(Unary::Not, sql[&id].clone(), true);
            bad.push((
                scoped(Sql::predicates(true, true, [value.is_null(true), invalid])),
                HistoryCheck::Type,
                format!("invalid declared type for {label}"),
            ));
        }
    }
    Ok(bad)
}
