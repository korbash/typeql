//! A physical optional table cannot witness its own omissions. Keep the
//! statement about missing rows separate from its ordinary row checks.
use super::*;
use crate::statistics::{Counter, CounterSource, Job};

pub(in crate::data_tests) fn optional_conditions(
    store: &Store,
    relation: &TestRelation<'_>,
    checks: Vec<(Arc<FactCheck>, DataTest)>,
    tests: &mut Vec<DataTest>,
    mut batch: Option<&mut Batch>,
) -> Result<()> {
    let actual = Table::new(store, relation.binding, relation.representation)?;
    let published = store.published_bindings(BindingKind::Table)?;
    let mut witnesses = Vec::new();
    for (binding, record) in &published {
        let Contract::Representation(rep) = &record.contract else {
            continue;
        };
        if rep.optional || !actual.reference.allows(rep) {
            continue;
        }
        let other = Table::new(store, binding, rep)?;
        if actual.domain == other.domain && actual.key.is_some() && actual.key == other.key {
            witnesses.push(other);
        }
    }
    let previous = batch
        .as_deref()
        .map(|b| b.previous.clone())
        .unwrap_or_default();
    for (field, template) in checks {
        let mut record = |other: Option<&Table<'_>>| -> Result<()> {
            let mut test = template.clone();
            test.id.push_str(":missing");
            test.description.push_str(
                " При пропуске строки optional условие и значение вычисляются на физических NULL",
            );
            let mut inputs = actual.inputs.clone();
            if let Some(other) = other {
                test.id.push_str(&format!(":{}", other.name()));
                test.description
                    .push_str(&format!(" для фактов из {}", other.name()));
                inputs.extend(other.inputs.clone());
            }
            test.description.push('.');
            test.fingerprint = fingerprint(&("optional_when", &template.fingerprint, &inputs))?;
            let query = match (other, template.reason.as_ref().or(template.error.as_ref())) {
                (None, _) => Err(CoreError::UnavailableReference(
                    "нет независимого полного перечисления фактов с тем же ключом и ролями для проверки пропусков optional".into(),
                )),
                (Some(_), Some(reason)) => Err(CoreError::UnavailableReference(reason.clone())),
                (Some(other), None) => sql::compile(
                    store,
                    relation,
                    &other.rows,
                    &[],
                    Comparison::AbsentWhen(&field),
                    &previous,
                ),
            };
            match query {
                Ok((examples, summary)) => {
                    test.sql = Some(examples);
                    if test.result_columns.is_empty() {
                        test.result_columns.push(crate::sql::ResultColumn {
                            name: "VIOLATION".into(),
                            kind: crate::sql::ResultColumnType::Integer,
                            nullable: false,
                        });
                    }
                    if let Some(batch) = batch.as_deref_mut() {
                        batch.add_job(Job {
                            id: fingerprint(&("missing", &test.fingerprint))?,
                            sql: summary,
                            parameters: vec![],
                            inputs,
                            columns: vec![Counter {
                                column: "C0".into(),
                                source: CounterSource::Violations {
                                    checks: vec![test.fingerprint.clone()],
                                },
                            }],
                        });
                    }
                }
                Err(error) => {
                    test.outcome = NO_EVIDENCE.into();
                    test.reason = Some(error.data_test_reason()?);
                    test.error = None;
                    test.result_columns.clear();
                }
            }
            if let Some(batch) = batch.as_deref_mut() {
                batch.test(test, vec![])?;
            } else {
                tests.push(test);
            }
            Ok(())
        };
        if witnesses.is_empty() {
            record(None)?;
        }
        for other in &witnesses {
            record(Some(other))?;
        }
    }
    Ok(())
}
