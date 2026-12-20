//! A formula's inverse is a contract over its declaration domain, not
//! over a stored column, an individual branch, or a displayed value.
use super::*;

pub(super) struct Guarantee {
    label: String,
    id: String,
    root: CellId,
    metric: CellId,
    location: Option<crate::lua_boundary::DeclarationLocation>,
}

pub(super) fn declarations(store: &Store) -> Result<Vec<Guarantee>> {
    let mut contracts = Vec::new();
    for (key, name) in store.cell_names()? {
        if key.domain().is_none() {
            continue;
        }
        let Some(formula) = store.formula(&name.cell)? else {
            continue;
        };
        if !matches!(formula.operation, Operation::Formula { unique: true }) {
            continue;
        }
        let Some(crate::storage::CellInput::Cell(root)) = formula.inputs.first() else {
            return Err("inverse metric without a declared population".into());
        };
        contracts.push(Guarantee {
            label: key.diagnostic(),
            id: fingerprint(&("metric_inverse", &key, name.cell))?,
            root: *root,
            metric: name.cell,
            location: name.metadata.definition().cloned(),
        });
    }
    Ok(contracts)
}

impl Guarantee {
    pub(super) fn record(
        self,
        store: &Store,
        tests: &mut Vec<DataTest>,
        batch: Option<&mut Batch>,
        base: &BTreeMap<&str, &Table<'_>>,
        allowed: Arc<BTreeSet<String>>,
    ) -> Result<()> {
        let Self {
            label,
            id,
            root,
            metric,
            location,
        } = self;
        let mut inputs = BTreeMap::new();
        let query = sql::inverse_contract(store, &root, metric, allowed).and_then(|query| {
            for scan in &query.scans {
                let input = base.get(scan.as_str()).ok_or_else(|| {
                    CoreError::UnavailableReference("не подтверждён вход проверки метрики".into())
                })?;
                inputs.extend(batch::inputs(
                    store,
                    input.rows.binding,
                    input.rows.representation,
                )?);
            }
            Ok(query)
        });
        let (sql, summary, reason) = match query {
            Ok(q) => (Some(q.violations), Some(q.summary), None),
            Err(error) => (None, None, Some(error.data_test_reason()?)),
        };
        let guarantee = format!("Метрика {label} определена и инъективна на всей области объявления. Нарушение — NULL или значение, которое несут несколько фактов.");
        if let Some(batch) = batch {
            let evidence = match sql {
                Some(sql) => Evidence::Sql {
                    sql,
                    parameters: vec![],
                },
                None => Evidence::NoEvidence {
                    reason: reason.expect("missing evidence"),
                },
            };
            return batch.comparison(
                batch::Plan::Recomputed,
                None,
                inputs,
                summary,
                Check {
                    id,
                    kind: CheckKind::Unique,
                    declarations: location.into_iter().collect(),
                    guarantee,
                    prerequisites: vec![],
                    unit: Unit::Values,
                    evidence,
                },
            );
        }
        use crate::sql::{ResultColumn, ResultColumnType};
        tests.push(DataTest {
            id: format!("unique:{label}:{id}"),
            fingerprint: id,
            check: "unique".into(),
            table: label.clone(),
            storage: TestStorage {
                database: String::new(),
                table: String::new(),
            },
            columns: vec![],
            subject: Some(label),
            premises: vec![],
            description: guarantee,
            origin: location.map(|p| TestOrigin {
                path: store.canonical_file_path(&p.path),
                line: p.line,
            }),
            outcome: if sql.is_some() {
                "query"
            } else {
                "no_evidence"
            }
            .into(),
            result_columns: if sql.is_some() {
                vec![
                    ResultColumn {
                        name: "missing".into(),
                        kind: ResultColumnType::Bool,
                        nullable: false,
                    },
                    ResultColumn {
                        name: "occurrences".into(),
                        kind: ResultColumnType::Integer,
                        nullable: false,
                    },
                ]
            } else {
                vec![]
            },
            reason,
            sql,
            error: None,
        });
        Ok(())
    }
}
