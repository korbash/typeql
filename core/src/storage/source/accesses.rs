//! Dot reads own one token, independently of declaration statement ranges.
//! Keep the token coordinate in regions and use a point key in regions.by_file.
//! No file walk or offset rewrite is needed on a trivia-only save.
use super::*;
use std::collections::BTreeSet;

fn token_region(path: &str, field: usize) -> String {
    // A file path cannot contain NUL. The existing plain file keys continue
    // to enumerate only statement regions for declaration metadata.
    format!("{path}\0{field}")
}

impl Store {
    /// Refinement changes the type at this use but preserves the operation
    /// underneath. Wrappers can appear or disappear on a warm rebuild.
    pub(crate) fn before_refinement(&self, mut cell: CellId) -> Result<CellId> {
        loop {
            crate::interrupt::check()?;
            let built = self.require_cell(&cell)?;
            if !matches!(
                built.formula.operation,
                cell_operation::Operation::Refine(_)
            ) {
                return Ok(cell);
            }
            let Some(CellInput::Cell(value)) = built.formula.inputs.first() else {
                return Err(crate::CoreError::Internal(
                    "missing refinement input".into(),
                ));
            };
            cell = *value;
        }
    }

    pub(in crate::storage) fn store_member_region(
        &self,
        key: &CellNameKey,
        module: &str,
        path: &str,
        field: usize,
        present: bool,
    ) -> Result<()> {
        let owner = RegionOwner::Name {
            key: key.clone(),
            declared_by: module.into(),
        };
        let region = token_region(path, field);
        self.set_region(
            &owner,
            present.then_some((region.as_str(), region.as_bytes())),
            // A token row stores the index key itself.
            |bytes| {
                Ok(std::str::from_utf8(bytes)
                    .map_err(storage_error)?
                    .to_owned())
            },
        )
    }

    /// The constructor may belong to another file. Index the write where
    /// it ran, using the same token coordinate as the editor.
    pub(in crate::storage) fn update_prepared_region(
        &self,
        key: &CellNameKey,
        previous: Option<&CellName>,
        current: Option<&CellName>,
    ) -> Result<()> {
        fn site(name: &CellName) -> Option<(&str, &str, usize)> {
            let origin = &name.metadata;
            if !matches!(
                origin.provenance,
                NameProvenance::Export {
                    kind: NameKind::PreparedField(_),
                    ..
                }
            ) {
                return None;
            }
            Some((
                origin.owner(),
                &origin.definition()?.path,
                origin.definition_token()?,
            ))
        }
        let old = previous.and_then(site);
        let new = current.and_then(site);
        if old != new {
            for (point, present) in [(old, false), (new, true)] {
                if let Some((module, path, token)) = point {
                    self.store_member_region(
                        key,
                        module,
                        &self.canonical_file_path(path),
                        token,
                        present,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Declaration anchors and read sites are relative to the same token stream.
    pub(crate) fn current_access(&self, path: &str, source_hash: &str) -> Result<bool> {
        crate::interrupt::check()?;
        Ok(self
            .source_record(path)?
            .is_none_or(|file| file.semantic_hash.as_deref() == Some(source_hash)))
    }

    fn visit_token_sites(
        &self,
        path: &str,
        field: usize,
        mut visit: impl FnMut(CellNameKey, CellName) -> Result<bool>,
    ) -> Result<bool> {
        let region = token_region(&self.canonical_file_path(path), field);
        read!(self, tx, {
            let regions = tx.open_table(REGIONS).map_err(storage_error)?;
            let files = tx
                .open_multimap_table(REGION_FILES)
                .map_err(storage_error)?;
            for entry in files.get(region.as_str()).map_err(storage_error)? {
                crate::interrupt::check()?;
                let entry = entry.map_err(storage_error)?;
                let owner = entry.value();
                if regions
                    .get(owner)
                    .map_err(storage_error)?
                    .is_none_or(|r| r.value() != region.as_bytes())
                {
                    return Ok(false);
                }
                let RegionOwner::Name { key, declared_by } = decode(owner)?;
                let Some(name) = self
                    .cell_get_name(&key)?
                    .filter(|n| n.metadata.owner() == declared_by)
                else {
                    return Ok(false);
                };
                if !visit(key, name)? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }

    /// The same assignment can run against both a published dimension and
    /// a local image. Require a single owner across both kinds of declaration.
    pub(crate) fn declaration_at(
        &self,
        path: &str,
        line: u64,
        token: Option<usize>,
        name: &str,
    ) -> Result<Option<(CellNameKey, CellName)>> {
        let canonical = self.canonical_file_path(path);
        let here = |binding: &CellName| {
            binding.metadata.definition().is_some_and(|site| {
                site.line == line && self.canonical_file_path(&site.path) == canonical
            })
        };
        let mut found: Option<(CellNameKey, CellName)> = None;
        if let Some(token) = token {
            let unique = self.visit_token_sites(path, token, |key, binding| {
                if found
                    .as_ref()
                    .is_some_and(|(_, site)| site.cell != binding.cell)
                    || !matches!(
                        key,
                        CellNameKey::Project(ProjectName::LocalDimension { .. })
                    )
                    || !matches!(
                        &binding.metadata.provenance,
                        NameProvenance::Export { kind: NameKind::PreparedField(field), .. }
                            if field == name
                    )
                    || binding.metadata.definition_token() != Some(token)
                    || !here(&binding)
                {
                    return Ok(false);
                }
                found = Some((key, binding));
                Ok(true)
            })?;
            if !unique {
                return Ok(None);
            }
        }
        // Public regions cover statements. Filter their keys before loading
        // any Names, including other exports of the same file.
        for (owner, _) in self.regions_for_file(path)? {
            crate::interrupt::check()?;
            let RegionOwner::Name { key, declared_by } = decode(&owner)?;
            if !key.public_export() || !key.member().is_some_and(|(_, field)| field == name) {
                continue;
            }
            let Some(binding) = self.cell_get_name(&key)? else {
                continue;
            };
            if binding.metadata.owner() != declared_by
                || !here(&binding)
                || token
                    .zip(binding.metadata.definition_token())
                    .is_some_and(|(a, b)| a != b)
            {
                continue;
            }
            if found.is_some() {
                return Ok(None);
            }
            found = Some((key, binding));
        }
        Ok(found)
    }

    /// None means the request is stale or ambiguous. Only an empty set permits syntax
    /// recovery, e.g. for an unfinished expression or a non-model editor file.
    pub(crate) fn member_reads(
        &self,
        path: &str,
        field: usize,
        source_hash: &str,
    ) -> Result<Option<BTreeSet<CellId>>> {
        if !self.current_access(path, source_hash)? {
            return Ok(None);
        }
        let mut reads = BTreeSet::new();
        let mut other = false;
        let unique = self.visit_token_sites(path, field, |key, name| {
            let CellNameKey::Project(ProjectName::MemberRead { member_path, .. }) = &key else {
                return Ok(false);
            };
            if let Some(path) = member_path {
                if !self.follow_member_path(name.cell, path, &mut reads)? {
                    return Ok(false);
                }
            } else {
                other = true;
            }
            Ok(reads.len() <= 1 && (!other || reads.is_empty()))
        })?;
        Ok(unique.then_some(reads))
    }

    /// A shared operand may have different refinements in different arms.
    /// Visit each (path row, actual cell) once and require a unique result.
    fn follow_member_path(
        &self,
        root: CellId,
        path: &MemberPath,
        reads: &mut BTreeSet<CellId>,
    ) -> Result<bool> {
        if path.is_empty() {
            reads.insert(root);
            return Ok(reads.len() == 1);
        }
        let mut pending = vec![(path.len(), root)];
        let mut seen = BTreeSet::new();
        while let Some((row, cell)) = pending.pop() {
            crate::interrupt::check()?;
            if row == 0 {
                reads.insert(cell);
                if reads.len() > 1 {
                    return Ok(false);
                }
                continue;
            }
            let cell = self.before_refinement(cell)?;
            if !seen.insert((row, cell)) {
                continue;
            }
            let input = self.require_cell(&cell)?;
            for &(slot, next) in &path[row - 1] {
                let Some(CellInput::Cell(child)) = input.formula.inputs.get(slot) else {
                    return Ok(false);
                };
                if next >= row {
                    return Ok(false);
                }
                pending.push((next, *child));
            }
        }
        Ok(reads.len() == 1)
    }
}
