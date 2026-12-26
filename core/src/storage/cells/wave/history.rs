//! Retarget a prepared publication when the number of fields changes. Existing
//! fields follow their own cell edges. Only added / withdrawn names need work.
use super::*;
use crate::{history, semantic_plan::values::StaticType};
use operation::Operation;

impl Store {
    fn batch_roles(
        &self,
        declaration: CellId,
        complete: &mut impl FnMut(Formula, Option<&CellId>) -> Result<CellId>,
    ) -> Result<Vec<(CellId, String, CellId)>> {
        let batch = complete(
            history::recipe(Operation::HistoryBatch, [declaration]),
            None,
        )?;
        let key = self
            .cell_dimension_domain(&batch)?
            .ok_or("missing history batch")?
            .key()?;
        history::BATCH_FIELDS
            .into_iter()
            .map(|(name, role)| {
                Ok((
                    key,
                    name.into(),
                    complete(history::field(batch, role), None)?,
                ))
            })
            .collect()
    }

    fn other_batch_owner(
        &self,
        declaration: CellId,
        object: &NameKey,
        namespace: &str,
        module: &str,
    ) -> Result<bool> {
        for user in self.cell_users(&declaration)? {
            let User::Cell(history) = user else {
                continue;
            };
            if !matches!(
                self.require_cell(&history)?.formula.operation,
                Operation::History | Operation::FamilyHistory(_)
            ) {
                continue;
            }
            for (key, owner) in self.cell_root_users(&history)? {
                if key == *object || owner != module || !matches!(key, NameKey::Object { .. }) {
                    continue;
                }
                if self.cell_get_name(&key)?.is_some_and(|candidate| {
                    candidate.cell == history
                        && candidate.source.is_none()
                        && matches!(&candidate.metadata.provenance, NameProvenance::Export {
                        kind: NameKind::PreparedExport(ns), ..
                    } if ns == namespace)
                }) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn history_shape(&self, cell: CellId) -> Result<Option<history::Domain>> {
        if matches!(self.require_cell(&cell)?.result.r#type, StaticType::Set(_)) {
            return history::domain(cell, &mut self.fetch());
        }
        Ok(None)
    }

    pub(super) fn history_exports(
        &self,
        old: CellId,
        new: CellId,
        select: &mut impl FnMut(&Formula, Option<&Wave>) -> Result<Formula>,
        complete: &mut impl FnMut(Formula, Option<&CellId>) -> Result<CellId>,
        diagnostics: &mut DiagnosticUpdates,
    ) -> Result<BTreeSet<NameKey>> {
        let mut changed = BTreeSet::new();
        let before = self.history_shape(old)?;
        let after = self.history_shape(new)?;
        let fields = |d: &Option<history::Domain>| {
            d.iter()
                .flat_map(|d| d.fields.keys().filter(|name| *name != "id").cloned())
                .collect::<BTreeSet<_>>()
        };
        let previous = fields(&before);
        let current = fields(&after);
        let registry = |d: &Option<history::Domain>| {
            d.as_ref()
                .filter(|d| d.kind == history::Kind::History)
                .map(|d| d.declaration)
        };
        let old_batch = registry(&before);
        let new_batch = registry(&after);
        if previous == current && old_batch == new_batch {
            return Ok(changed);
        }

        for (object, module) in self.cell_root_users(&old)? {
            if !matches!(object, NameKey::Object { .. }) {
                continue;
            }
            let Some(name) = self
                .cell_get_name(&object)?
                .filter(|n| n.cell == old && n.source.is_none() && n.metadata.owner() == module)
            else {
                continue;
            };
            let NameProvenance::Export {
                kind: NameKind::PreparedExport(namespace),
                publication,
            } = &name.metadata.provenance
            else {
                continue;
            };
            let origin = name.metadata.owner_origin();
            let mut additions = Vec::new();
            if old_batch != new_batch {
                if let Some(declaration) = old_batch {
                    if !self.other_batch_owner(declaration, &object, namespace, &module)? {
                        for (key, field, cell) in self.batch_roles(declaration, complete)? {
                            let address = NameKey::metric(namespace, field, key);
                            self.withdraw_batch_role(&address, &module, &cell)?;
                            changed.insert(address);
                        }
                    }
                }
                if let Some(declaration) = new_batch {
                    for (key, field, cell) in self.batch_roles(declaration, complete)? {
                        additions.push((key, field, cell, true));
                    }
                }
            }
            if let Some(d) = before.as_ref() {
                let key = self
                    .cell_dimension_domain(&old)?
                    .ok_or("missing history domain")?
                    .key()?;
                for field in previous.difference(&current) {
                    let address = NameKey::metric(namespace, field, key);
                    self.cell_remove_candidate(&address, &module, &d.fields[field])?;
                    changed.insert(address);
                }
            }
            if let Some(d) = after.as_ref() {
                let key = self
                    .cell_dimension_domain(&new)?
                    .ok_or("missing history domain")?
                    .key()?;
                for field in current.difference(&previous) {
                    let cell = complete(d.projection(field), None)?;
                    additions.push((key, field.clone(), cell, false));
                }
            }
            for (key, field, cell, batch) in additions {
                let address = NameKey::metric(namespace, &field, key);
                let candidate = Name {
                    cell,
                    source: None,
                    metadata: NameMetadata::new(
                        origin.clone(),
                        NameProvenance::Declaration {
                            kind: NameKind::MetricDeclaration,
                            reference: String::new(),
                            publication: Publication {
                                doc: PublicationDoc::Undocumented,
                                ..publication.clone()
                            },
                            exported_at: None,
                        },
                    ),
                };
                if batch {
                    self.put_batch_role(&address, &candidate)?;
                } else if let Some(holder) = self
                    .cell_get_name(&address)?
                    .filter(|other| other.metadata.owner() == module)
                {
                    self.cell_park_duplicate(&address, &candidate, &holder)?;
                } else {
                    self.cell_put_name(&address, &candidate)?;
                }
                changed.insert(address.clone());
                diagnostics.refresh.insert((address, module.clone()));

                // As for a direct export, validate the entire overload family.
                let validation = NameKey::MetricValidation {
                    module: module.clone(),
                    namespace: namespace.into(),
                    name: Some(field.clone()),
                };
                if self.cell_get_name(&validation)?.is_none() {
                    let family = NameKey::MetricFamily {
                        namespace: namespace.into(),
                        name: field.clone(),
                    };
                    let guard = Formula {
                        operation: Operation::MetricFamily {
                            key: family,
                            groups: None,
                        },
                        inputs: vec![],
                    };
                    let cell = complete(select(&guard, None)?, None)?;
                    self.cell_put_name(
                        &validation,
                        &Name {
                            cell,
                            source: None,
                            metadata: NameMetadata::new(
                                origin.clone(),
                                NameProvenance::MetricValidation(publication.definition.clone()),
                            ),
                        },
                    )?;
                    diagnostics
                        .refresh
                        .insert((validation.clone(), module.clone()));
                    changed.insert(validation);
                }
            }
        }
        Ok(changed)
    }
}
