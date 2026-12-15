use super::*;

impl Store {
    /// A member records both its selected cell and the exact keys it consulted.
    /// Match the two in this revision. Only names of that exact cell are
    /// aliases. Selection verifies its canonical alias is the least such key.
    /// A prepared field need not have a public declaration at all.
    pub(crate) fn selected_member_name(
        &self,
        formula: &CellFormula,
        selected: &CellId,
    ) -> Result<Option<(CellNameKey, CellName)>> {
        let mut found: Option<(CellNameKey, CellName)> = None;
        for input in &formula.inputs {
            let CellInput::Name(key @ (CellNameKey::Metric { .. } | CellNameKey::Object { .. })) =
                input
            else {
                continue;
            };
            if found.as_ref().is_some_and(|(alias, _)| alias <= key) {
                continue;
            }
            if let Some(binding) = self.cell_get_name(key)?.filter(|b| b.cell == *selected) {
                found = Some((key.clone(), binding));
            }
        }
        Ok(found)
    }

    fn local_descriptor_sites(&self, cell: &CellId) -> Result<Vec<NameMetadata>> {
        let mut sites = Vec::new();
        for user in self.cell_users(cell)? {
            crate::interrupt::check()?;
            let CellUser::Name {
                key: key @ CellNameKey::Project(ProjectName::LocalDimension { .. }),
                declared_by,
            } = user
            else {
                continue;
            };
            if let Some(binding) = self
                .cell_get_name(&key)?
                .filter(|binding| binding.cell == *cell && binding.metadata.owner() == declared_by)
            {
                sites.push(binding.metadata);
            }
        }
        Ok(sites)
    }

    /// Local fields have no public Metric key. The selected cell and its
    /// spelling are already fixed by the member application. Each assignment
    /// saves the new descriptor, so the latest site can belong to a different
    /// field, even to one sharing this exact formula.
    pub(crate) fn prepared_member_origin(
        &self,
        mut receiver: CellId,
        selected: CellId,
        name: &str,
    ) -> Result<Option<NameMetadata>> {
        use cell_operation::{prepared_fields, Operation};
        let descriptor = loop {
            crate::interrupt::check()?;
            let cell = self.require_cell(&receiver)?;
            if !matches!(cell.formula.operation, Operation::NamedValue { .. }) {
                break cell;
            }
            let Some(CellInput::Cell(next)) = cell.formula.inputs.first() else {
                return Ok(None);
            };
            receiver = *next;
        };
        let Some((domain, mut fields)) = prepared_fields(&descriptor.formula) else {
            return Ok(None);
        };
        let matches_field = |(label, cell): (&str, &CellId)| label == name && *cell == selected;
        if !fields.any(matches_field) {
            return Ok(None);
        }
        let sites = self.local_descriptor_sites(&receiver)?;
        let projection = matches!(
            self.require_cell(&selected)?.formula.operation,
            Operation::PreparedProjection(_)
        );
        let defines = |site: &NameMetadata| match &site.provenance {
            NameProvenance::Export {
                kind: NameKind::PreparedField(field),
                ..
            } => field == name,
            NameProvenance::Export {
                kind: NameKind::Export,
                ..
            } => projection,
            _ => false,
        };
        // A shared descriptor may have been produced by different callers
        // or in different orders. Every receiver must lead to the same write.
        let receiver_key = |site: &NameMetadata| {
            (site.owner().to_owned(), site.construction().cloned())
        };
        let mut earlier = std::collections::BTreeMap::new();
        let mut found: Option<NameMetadata> = None;
        let mut record = |site: NameMetadata| {
            if site.definition().is_none() {
                return false;
            }
            if let Some(other) = &found {
                return other.definition() == site.definition()
                    && other.definition_token() == site.definition_token();
            }
            found = Some(site);
            true
        };
        for site in sites {
            if !defines(&site) {
                earlier.insert(receiver_key(&site), false);
            } else if !record(site) {
                return Ok(None);
            }
        }
        if earlier.is_empty() {
            return Ok(found);
        }
        // Walk users once, even when many receivers share the selected cell.
        for user in self.cell_users(&selected)? {
            crate::interrupt::check()?;
            let CellUser::Cell(id) = user else { continue };
            if id == receiver {
                continue;
            }
            let prior = self.require_cell(&id)?;
            let Some((base, mut fields)) = prepared_fields(&prior.formula) else {
                continue;
            };
            if base != domain || !fields.any(matches_field) {
                continue;
            }
            for site in self.local_descriptor_sites(&id)? {
                if !defines(&site) {
                    continue;
                }
                let Some(resolved) = earlier.get_mut(&receiver_key(&site)) else {
                    continue;
                };
                if !record(site) {
                    return Ok(None);
                }
                *resolved = true;
            }
        }
        Ok(found.filter(|_| earlier.values().all(|resolved| *resolved)))
    }
}
