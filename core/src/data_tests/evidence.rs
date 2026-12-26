//! Manifest entries backed by the consumer's catalog and load ledger.
//! No request-time I/O and no data-dependent cells.
use super::batch::{address, Batch};
use super::{declared_type, fingerprint, origin};
use crate::lua_boundary::DeclarationLocation;
use crate::model::PhysicalType;
use crate::semantic_plan::{identity::BuiltinKind, Type};
use crate::statistics::{Check, CheckKind, Evidence, Unit};
use crate::storage::bindings::{physical_columns, BindingKind, Contract};
use crate::storage::Store;
use crate::CoreError;
use std::collections::BTreeMap;

pub(super) fn append(store: &Store, batch: &mut Batch) -> Result<(), CoreError> {
    for (binding, record, cause) in store.bindings_with_causes(BindingKind::Table)? {
        // The ordinary registry already reports rejected declarations.
        if let Some(cause) = cause {
            if cause.invalidates_data_test() {
                return Err(cause);
            }
            continue;
        }
        let Contract::Representation(table) = record.contract else {
            continue;
        };
        let Some((database, name)) = table.storage.table() else {
            continue;
        };
        let input = address(database, name);
        let declarations: Vec<_> = origin(store, &binding)?
            .map(|location| DeclarationLocation {
                path: location.path,
                line: location.line,
            })
            .into_iter()
            .collect();
        let mut columns = BTreeMap::new();
        for (column, cell) in physical_columns(store, &table)? {
            if table.unused.contains(&column) {
                continue;
            }
            let dtype =
                declared_type(store, &cell)?.without_null(&Type::builtin(BuiltinKind::Null))?;
            // A nominal reference needs the representation of a separate
            // identity. A VARIANT carrier alone cannot certify that layout.
            let expected = if dtype.nominal_roots().is_some() || dtype.is_empty()? {
                "unknown"
            } else if let Some(fields) = dtype.product_layout(&Type::builtin(BuiltinKind::Null))? {
                match table
                    .document_storage(store, &column)?
                    .and_then(|f| f.storage())
                {
                    Some(crate::model::DocumentStorage::Text) => "json_text",
                    Some(crate::model::DocumentStorage::Variant) => "json_variant",
                    None if fields.first().is_none_or(|field| field.name == "1") => "json_array",
                    None => "json_object",
                }
            } else {
                match PhysicalType::logical(&dtype) {
                    Ok(ty) => ty.projection(),
                    Err(cause) if cause.invalidates_data_test() => return Err(cause),
                    Err(_) if dtype.storage_kind()? == crate::storage_kind::StorageKind::Record => {
                        "unknown"
                    }
                    Err(cause) => return Err(cause),
                }
            };
            columns.insert(column, expected.to_owned());
        }
        let schema = Evidence::Schema {
            input: input.clone(),
            columns,
        };
        let id = fingerprint(&("schema", &binding, &schema))?;
        batch
            .ids
            .insert(format!("schema:{}", table.name), id.clone());
        batch.add_check(Check {
            id,
            kind: CheckKind::Schema,
            declarations: declarations.clone(),
            guarantee: format!("Таблица {input} доступна, каждая используемая колонка читается в требуемом представлении."),
            prerequisites: vec![],
            unit: Unit::Tables,
            evidence: schema,
        });
        if let Some(max_lag) = table.max_lag {
            let freshness = Evidence::Freshness {
                input: input.clone(),
                max_lag,
            };
            let id = fingerprint(&("freshness", &binding, &freshness))?;
            batch
                .ids
                .insert(format!("freshness:{}", table.name), id.clone());
            batch.add_check(Check {
                id,
                kind: CheckKind::Freshness,
                declarations,
                guarantee: format!(
                    "Подтверждённое сквозное отставание {input} не превышает {max_lag} с."
                ),
                prerequisites: vec![],
                unit: Unit::Tables,
                evidence: freshness,
            });
        }
    }
    Ok(())
}
