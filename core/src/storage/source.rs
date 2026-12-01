//! Positions are presentation data. Keep one semantic source anchor and map
//! locations on reads/writes, without invalidating the semantic graph for trivia.
use super::*;
use typeql_protocol::lua::Tokens;
pub(super) struct Analysis {
    file: FileRecord,
    statements: Vec<typeql_protocol::lua::Statement>,
    tokens: Tokens,
}
pub(super) struct PositionMap {
    from: String,
    to: String,
    edits: Vec<typeql_protocol::lua::TokenEdit>,
}
impl Store {
    pub(crate) fn returned_view_location(&self, path: &str) -> Result<DeclarationLocation> {
        let line = self
            .source_record(path)?
            .and_then(|file| typeql_protocol::lua::returned_view_line(file.source.as_deref()?))
            .unwrap_or(1) as u64;
        Ok(DeclarationLocation {
            path: path.into(),
            line,
        })
    }

    fn analyze_source(&self, path: &str) -> Result<Option<std::sync::Arc<Analysis>>> {
        if let Some(analysis) = self.source_analysis.borrow().get(path).cloned() {
            return Ok(Some(analysis));
        }
        let Some(file) = self.source_record(path)? else {
            return Ok(None);
        };
        let Some(source) = file.locations_source.as_deref().or(file.source.as_deref()) else {
            return Ok(None);
        };
        let Some(statements) = typeql_protocol::lua::statements(source) else {
            return Ok(None);
        };
        let Some(tokens) = Tokens::parse(source) else {
            return Ok(None);
        };
        let analysis = std::sync::Arc::new(Analysis {
            file,
            statements,
            tokens,
        });
        self.source_analysis
            .borrow_mut()
            .insert(path.into(), analysis.clone());
        Ok(Some(analysis))
    }
    pub(crate) fn source_documentation(
        &self,
        location: &DeclarationLocation,
    ) -> Result<Option<String>> {
        Ok(self.analyze_source(&location.path)?.and_then(|analysis| {
            analysis
                .tokens
                .documentation
                .get(&(location.line as usize))
                .cloned()
        }))
    }
    /// A trivia save updates only existing Name metadata. Reuse saved module
    /// outputs and source regions; no declaration execution or name-table scan.
    pub(super) fn refresh_name_documentation(
        &self,
        file: &FileRecord,
        next: Option<&str>,
        tokens: Option<&Tokens>,
    ) -> Result<()> {
        let Some((before, after)) = file.source.as_deref().zip(next) else {
            return Ok(());
        };
        let Some((a, b)) = Tokens::parse(before).zip(tokens) else {
            return Ok(());
        };
        if a.hash != b.hash {
            return Ok(());
        }
        let edits = a.position_edits(b, before, after);
        let starts = std::iter::once(0)
            .chain(before.match_indices('\n').map(|(i, _)| i + 1))
            .collect::<Vec<_>>();
        let next_starts = std::iter::once(0)
            .chain(after.match_indices('\n').map(|(i, _)| i + 1))
            .collect::<Vec<_>>();
        for key in self.source_export_names(&file.path)? {
            let Some(mut candidate) = self.cell_get_name(&key)? else {
                continue;
            };
            let Some(location) = candidate.metadata.definition() else {
                continue;
            };
            if location.path != file.path {
                continue;
            }
            let Some(byte) = starts.get(location.line.saturating_sub(1) as usize) else {
                continue;
            };
            let byte = map_source_byte(&edits, after, *byte, false, false, false);
            let line = next_starts.partition_point(|start| *start <= byte);
            let doc = b.documentation.get(&line).cloned();
            if candidate.metadata.refresh_source_doc(doc) {
                self.cell_update_name_metadata(&key, candidate)?;
            }
        }
        Ok(())
    }
    pub(super) fn source_record(&self, path: &str) -> Result<Option<FileRecord>> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
        read!(self, tx, {
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let record = files
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|f| decode(f.value()))
                .transpose()?;
            Ok(record)
        })
    }
    pub(super) fn code_policy(
        &self,
        file: &mut FileRecord,
    ) -> Result<typeql_protocol::lua::ModulePolicy> {
        if file
            .constructor
            .as_ref()
            .is_none_or(|policy| policy.module_conservative.is_none())
        {
            file.constructor = file
                .source
                .as_deref()
                .map(typeql_protocol::lua::constructor_policy);
            if !self.read_only {
                self.write(|tx| {
                    tx.open_table(FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .insert(file.path.as_str(), encode(file)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(())
                })?;
                self.changed.set(true);
            }
        }
        Ok(file
            .constructor
            .clone()
            .unwrap_or_else(|| typeql_protocol::lua::ModulePolicy {
                conservative: vec!["source unavailable".into()],
                ..Default::default()
            }))
    }
    fn sources(&self, path: &str) -> Result<Option<std::sync::Arc<PositionMap>>> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
        if let Some(map) = self.position_cache.borrow().get(&path) {
            return Ok(map.clone());
        }
        let sources = read!(self, tx, {
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(file) = files
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(None);
            };
            let file: FileRecord = decode(file.value())?;
            let current = file.source;
            let current = self.loaded_sources.borrow().get(&path).cloned().or(current);
            Ok(file.locations_source.zip(current).filter(|(a, b)| a != b))
        })?;
        let map = sources.and_then(|(from, to)| {
            let edits = typeql_protocol::lua::token_edits_recover(&from, &to)?;
            Some(std::sync::Arc::new(PositionMap { from, to, edits }))
        });
        self.position_cache.borrow_mut().insert(path, map.clone());
        Ok(map)
    }
    fn position_location(&self, location: &mut DeclarationLocation, original: bool) -> Result<()> {
        if let Some(map) = self.sources(&location.path)? {
            location.line = map.line(location.line, original);
        }
        Ok(())
    }
    pub(super) fn position_name_metadata(
        &self,
        metadata: &mut NameMetadata,
        original: bool,
    ) -> Result<()> {
        if let Some(location) = &mut metadata.construction {
            self.position_location(location, original)?;
        }
        metadata
            .provenance
            .visit_locations(&mut |location| self.position_location(location, original))
    }
}

/// Source ownership is canonical; the file multimap is its navigation index.
pub(super) const REGIONS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("regions");
pub(super) const REGION_FILES: redb::MultimapTableDefinition<&str, &[u8]> =
    redb::MultimapTableDefinition::new("regions.by_file");
#[derive(Clone, Serialize, Deserialize)]
pub(super) enum RegionOwner {
    Name {
        key: CellNameKey,
        declared_by: String,
    },
}
pub(super) fn region_key(owner: &RegionOwner) -> Result<Vec<u8>> {
    canonical_key(owner)
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Region {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub line: u64,
    #[serde(default)]
    location_byte: Option<usize>,
}
impl Store {
    pub(super) fn regions_for_file(&self, path: &str) -> Result<Vec<(Vec<u8>, Region)>> {
        read!(self, tx, {
            let regions = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = Vec::new();
            for owner in tx
                .open_multimap_table(REGION_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(path)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let owner = owner
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .value()
                    .to_vec();
                if let Some(region) = regions
                    .get(owner.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    rows.push((owner, decode(region.value())?));
                }
            }
            Ok(rows)
        })
    }
    pub(in crate::storage) fn record_name_region(
        &self,
        key: &CellNameKey,
        value: &CellName,
    ) -> Result<()> {
        let Some(mut location) = value.metadata.definition().cloned() else {
            return Ok(());
        };
        self.position_location(&mut location, true)?;
        self.record_owned_region(
            RegionOwner::Name {
                key: key.clone(),
                declared_by: value.metadata.owner().into(),
            },
            key.member().expect("public name").1,
            &location,
        )
    }
    pub(in crate::storage) fn remove_name_region(
        &self,
        key: &CellNameKey,
        declared_by: &str,
    ) -> Result<()> {
        let owner = region_key(&RegionOwner::Name {
            key: key.clone(),
            declared_by: declared_by.into(),
        })?;
        self.write(|tx| {
            let region = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .remove(owner.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| decode::<Region>(row.value()))
                .transpose()?;
            if let Some(region) = region {
                tx.open_multimap_table(REGION_FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(region.file.as_str(), owner.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }
    fn record_owned_region(
        &self,
        owner: RegionOwner,
        name: &str,
        location: &DeclarationLocation,
    ) -> Result<()> {
        let line = location.line;
        let Some(analysis) = self.analyze_source(&location.path)? else {
            return Ok(());
        };
        let file = &analysis.file;
        let source = file
            .locations_source
            .as_deref()
            .or(file.source.as_deref())
            .unwrap();
        let statements = &analysis.statements;
        let matching = statements
            .iter()
            .filter(|s| s.first_line <= line as usize && s.last_line >= line as usize);
        let named = matching
            .clone()
            .filter(|s| s.name.as_deref() == Some(name))
            .min_by_key(|s| s.end - s.start);
        let enclosing = {
            statements
                .iter()
                .filter(|s| {
                    s.name.is_none()
                        && s.first_line <= line as usize
                        && s.last_line >= line as usize
                })
                .min_by_key(|s| s.end - s.start)
        };
        let nested = enclosing.and_then(|parent| {
            let mut fields = statements.iter().filter(|s| {
                s.name.as_deref() == Some(name) && s.start >= parent.start && s.end <= parent.end
            });
            let first = fields.next()?;
            fields.next().is_none().then_some(first)
        });
        let Some(statement) = named.or(nested).or(enclosing) else {
            return Ok(());
        };
        let owner_key = region_key(&owner)?;
        let region = Region {
            file: file.path.clone(),
            start: statement.start,
            end: statement.end,
            line,
            location_byte: Some(
                source
                    .split_inclusive('\n')
                    .take(line.saturating_sub(1) as usize)
                    .map(str::len)
                    .sum(),
            ),
        };
        let bytes =
            rmp_serde::to_vec(&region).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        self.write(|tx| {
            let mut regions = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let old = regions
                .get(owner_key.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| row.value().to_vec());
            if old.as_deref() == Some(bytes.as_slice()) {
                return Ok(());
            }
            if let Some(old) = old.map(|bytes| decode::<Region>(&bytes)).transpose()? {
                if old.file != file.path {
                    tx.open_multimap_table(REGION_FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .remove(old.file.as_str(), owner_key.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
            regions
                .insert(owner_key.as_slice(), bytes.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_multimap_table(REGION_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(file.path.as_str(), owner_key.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        Ok(())
    }
    /// Remap saved regions after code edits. This only updates source coordinates;
    /// semantic changes propagate through the immutable Cell and Name users.
    pub(super) fn update_source_regions(
        &self,
        file: &FileRecord,
        next: Option<&str>,
    ) -> Result<()> {
        let regions = self.regions_for_file(&file.path)?;
        if regions.is_empty() {
            return Ok(());
        }
        let edits = file
            .locations_source
            .as_deref()
            .or(file.source.as_deref())
            .zip(next)
            .and_then(|(before, after)| typeql_protocol::lua::token_edits_recover(before, after))
            .unwrap_or_default();
        let map = |byte, end, empty| {
            next.map_or(byte, |source| {
                map_source_byte(&edits, source, byte, false, end, empty)
            })
        };
        self.write(|tx| {
            let mut table = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for (id, mut region) in regions {
                let empty = region.start == region.end;
                let location = map(region.location_byte.unwrap_or(region.start), false, false);
                region.start = map(region.start, false, empty);
                region.end = map(region.end, true, empty).max(region.start);
                region.location_byte = Some(location);
                region.line = next.map_or(region.line, |source| {
                    source.as_bytes()[..location]
                        .iter()
                        .filter(|b| **b == b'\n')
                        .count() as u64
                        + 1
                });
                table
                    .insert(
                        id.as_slice(),
                        rmp_serde::to_vec(&region)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .as_slice(),
                    )
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }
}

impl Store {
    pub(super) fn position_callable(
        &self,
        code: &mut crate::lua_boundary::CallableCode,
        original: bool,
    ) -> Result<()> {
        if let Some(map) = self.sources(&code.path)? {
            code.line = map.line(code.line, original);
            code.last = map.line(code.last, original);
        }
        Ok(())
    }
}

#[cfg(test)]
mod propagation_tests {
    use super::*;
    #[test]
    fn trivia_updates_callable_positions_without_a_model_write() {
        use crate::lua_boundary::{CallableCode, CallableKey};
        let path = std::env::temp_dir().join(format!(
            "typeql-callable-positions-{}.lua",
            std::process::id()
        ));
        let before = "local function f()\n return 1\nend\nreturn f\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        let path_str = path.to_string_lossy();
        let key = CallableKey {
            module: "fixture".into(),
            selector: "namespace:[\"fixture\",\"f\"]".into(),
        };
        db.module_get(&key.module, &path_str).unwrap();
        db.define_namespace_callable(
            &key,
            Some(CallableCode {
                path: path_str.to_string(),
                line: 1,
                last: 3,
                parameters: Vec::new(),
                vararg: false,
                fallbacks: Default::default(),
                documentation: None,
                opaque: false,
            }),
        )
        .unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        db.reset_request();
        std::fs::write(&path, format!("-- heading\n{before}")).unwrap();
        db.file(&path_str).unwrap();
        let code = db.module_callable(&key).unwrap().unwrap();
        assert_eq!((code.line, code.last), (2, 4));
        assert_eq!(db.stats().object_writes, 0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn source_regions_follow_utf8_trivia_and_token_edits() -> Result<()> {
        let original = "local tq = require(\"typeql\")\nlocal p = tq.namespace(\"probe\")\np.Row = tq.dimension()\nlocal Row = p.Row:with_namespace(p)\n--- baseline\nRow:declare(\"a\", tq.String)\nRow:declare(\"b\", tq.String)\nRow:declare(\"c\", tq.String)\nreturn Row\n";
        let changed = original
            .replace("--- baseline", "--- жжжжж")
            .replace("c\", tq.String", "c\", tq.Integer");
        let pairs = [
            (original.to_owned(), changed.clone()),
            (changed, original.to_owned()),
            (
                "-- Привет 🐾\nlocal label = 'русский'\nstate.answer = label\nreturn label\n"
                    .into(),
                "-- Привёт🦊!\nlocal label = 'русский!'\nstate.answer = label\nreturn label\n"
                    .into(),
            ),
            (
                "-- ASCII\nlocal имя = 'a'\nstate.answer = имя\nreturn имя\n".into(),
                "-- кириллица\nlocal имя2 = 'ж'\nstate.answer = имя2\nreturn имя2\n".into(),
            ),
            (
                "-- notice\nlocal label = 'ascii'\nstate.answer = label\nreturn label\n".into(),
                "-- заметка\nlocal метка = 'привет'\nstate.answer = метка\nreturn метка\n".into(),
            ),
            (
                "-- заметка\nlocal метка = 'привет'\nstate.answer = метка\nreturn метка\n".into(),
                "-- notice\nlocal label = 'ascii'\nstate.answer = label\nreturn label\n".into(),
            ),
        ];
        for (before, after) in pairs {
            let edits = typeql_protocol::lua::token_edits_recover(&before, &after).unwrap();
            for (source, target, reverse) in [(&before, &after, false), (&after, &before, true)] {
                for byte in 0..=source.len() {
                    for end in [false, true] {
                        let mapped = map_source_byte(&edits, target, byte, reverse, end, false);
                        assert!(
                            target.is_char_boundary(mapped),
                            "{source} → {target}: {byte} → {mapped}"
                        );
                    }
                }
            }
            let db = Store::memory().unwrap();
            let path = "/virtual/positions.lua".to_owned();
            let file = FileRecord {
                path: path.clone(),
                source: Some(before.clone()),
                locations_source: Some(before.clone()),
                disk_hash: None,
                active_hash: None,
                semantic_hash: None,
                constructor: None,
                syntax: Vec::new(),
            };
            let before_lines = before.split_inclusive('\n').collect::<Vec<_>>();
            for (index, line) in before_lines.iter().enumerate() {
                if !line.starts_with("Row:declare") && !line.starts_with("state.answer") {
                    continue;
                }
                let start = before_lines[..index]
                    .iter()
                    .map(|line| line.len())
                    .sum::<usize>();
                let id = (index as u64).to_be_bytes();
                let data = rmp_serde::to_vec(&Region {
                    file: path.clone(),
                    start,
                    end: start + line.trim_end().len(),
                    line: index as u64 + 1,
                    location_byte: Some(start),
                })
                .unwrap();
                db.write(|tx| {
                    tx.open_table(REGIONS)
                        .unwrap()
                        .insert(id.as_slice(), data.as_slice())
                        .unwrap();
                    tx.open_multimap_table(REGION_FILES)
                        .unwrap()
                        .insert(path.as_str(), id.as_slice())
                        .unwrap();
                    Ok(())
                })?;
            }
            db.update_source_regions(&file, Some(&after))?;
            for (_, region) in db.regions_for_file(&path)? {
                let line = region.line as usize;
                let lines = after.split_inclusive('\n').collect::<Vec<_>>();
                let expected = lines[line - 1].trim_end();
                assert!(
                    expected.starts_with("Row:declare") || expected.starts_with("state.answer"),
                    "{after}"
                );
                assert!(
                    after.is_char_boundary(region.location_byte.unwrap()),
                    "{after}"
                );
                assert!(after.is_char_boundary(region.start), "{after}");
                assert!(after.is_char_boundary(region.end), "{after}");
                assert_eq!(&after[region.start..region.end], expected);
            }
        }
        Ok(())
    }

    #[test]
    fn name_source_anchors_follow_retarget_relocation_aliases_and_trivia_without_cell_roots(
    ) -> Result<()> {
        use crate::semantic_plan::values::{Completed, StaticType, Value as OwnedValue};
        let root = std::env::temp_dir().join(format!("typeql-name-anchors-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let first = root.join("first.lua");
        let second = root.join("second.lua");
        std::fs::write(&first, "ns.first=one\n").unwrap();
        std::fs::write(&second, "ns.alias=one\nns.first=two\n").unwrap();
        let db = Store::memory().unwrap();
        db.file(first.to_str().unwrap()).unwrap();
        db.file(second.to_str().unwrap()).unwrap();
        let cell = |name: &str| {
            let cell = db
                .cell_put(&CellFormula {
                    operation: crate::storage::cell_operation::Operation::Namespace(name.into()),
                    inputs: vec![],
                })
                .unwrap();
            db.cell_complete(
                &cell,
                &Completed::new(OwnedValue::Namespace(name.into()), StaticType::Namespace).unwrap(),
            )
            .unwrap();
            cell
        };
        let one = cell("one");
        let two = cell("two");
        let first_key = CellNameKey::object("sample", "first");
        let alias_key = CellNameKey::object("sample", "alias");
        let named = |cell: CellId, path: &std::path::Path, line: u64| CellName {
            source: None,
            cell,
            metadata: NameMetadata::new(
                NameOwner::from_module("caller"),
                NameProvenance::Export {
                    kind: NameKind::Export,
                    publication: Publication {
                        definition: DeclarationLocation {
                            path: path.to_string_lossy().into_owned(),
                            line,
                        },
                        doc: PublicationDoc::Explicit("alias".into()),
                    },
                },
            ),
        };
        db.cell_bind("sample", "first", &named(one.clone(), &first, 1))
            .unwrap();
        db.cell_bind("sample", "alias", &named(one.clone(), &second, 1))
            .unwrap();
        assert_eq!(
            db.source_export_names(first.to_str().unwrap()).unwrap(),
            vec![first_key.clone()]
        );
        assert_eq!(
            db.source_export_names(second.to_str().unwrap()).unwrap(),
            vec![alias_key.clone()]
        );
        db.cell_retarget_candidate(&first_key, "caller", &one, &two)
            .unwrap();
        assert_eq!(
            db.source_export_names(first.to_str().unwrap()).unwrap(),
            vec![first_key.clone()]
        );
        db.cell_bind("sample", "first", &named(two.clone(), &second, 2))
            .unwrap();
        assert!(db
            .source_export_names(first.to_str().unwrap())
            .unwrap()
            .is_empty());
        assert_eq!(
            db.source_export_names(second.to_str().unwrap()).unwrap(),
            vec![alias_key.clone(), first_key.clone()]
        );
        let old_links = read!(db, tx, {
            Ok(tx
                .open_multimap_table(REGION_FILES)
                .unwrap()
                .get(first.to_str().unwrap())
                .unwrap()
                .count())
        })
        .unwrap();
        assert_eq!(
            old_links, 0,
            "relocation removes the previous by_file entry"
        );
        db.cell_remove_candidate(&first_key, "caller", &two)
            .unwrap();
        db.cell_collect_garbage().unwrap();
        let remaining = read!(db, tx, {
            Ok(tx.open_table(REGIONS).unwrap().iter().unwrap().count())
        })
        .unwrap();
        assert_eq!(
            remaining, 1,
            "candidate removal deletes its region and retains only the alias"
        );
        assert!(
            db.formula(&two).unwrap().is_none(),
            "source anchors must not retain immutable cells"
        );
        assert_eq!(
            db.source_export_names(second.to_str().unwrap()).unwrap(),
            vec![alias_key]
        );
        db.commit().unwrap();
        db.start_command().unwrap();
        db.reset_request();
        std::fs::write(&second, "-- shifted\n\nns.alias=one\nns.first=two\n").unwrap();
        db.file(second.to_str().unwrap()).unwrap();
        let alias = db.cell_name("sample", "alias").unwrap().unwrap();
        assert_eq!(alias.metadata.definition().unwrap().line, 3);
        assert_eq!(alias.metadata.doc(), Some("alias"));
        std::fs::remove_dir_all(root).unwrap();
        Ok(())
    }
}

impl Store {}

fn map_source_byte(
    edits: &[typeql_protocol::lua::TokenEdit],
    target: &str,
    byte: usize,
    reverse: bool,
    end: bool,
    empty: bool,
) -> usize {
    let ranges = |edit: &typeql_protocol::lua::TokenEdit| {
        if reverse {
            (edit.after.clone(), edit.before.clone())
        } else {
            (edit.before.clone(), edit.after.clone())
        }
    };
    let index = edits.partition_point(|edit| ranges(edit).0.end < byte);
    if let Some(edit) = edits.get(index) {
        let (from, to) = ranges(edit);
        if from.is_empty() && byte == from.start {
            // Ends stay left of insertions. An empty original region spans the
            // insertion so neither end crosses the other.
            return if end == empty { to.end } else { to.start };
        }
        if byte == from.start {
            return to.start;
        }
        if byte == from.end {
            return to.end;
        }
        if from.contains(&byte) {
            return if end { to.end } else { to.start };
        }
    }
    let delta = index.checked_sub(1).map_or(0, |previous| {
        let (from, to) = ranges(&edits[previous]);
        to.end as isize - from.end as isize
    });
    let mapped = byte.saturating_add_signed(delta).min(target.len());
    if end {
        target.ceil_char_boundary(mapped)
    } else {
        target.floor_char_boundary(mapped)
    }
}

impl PositionMap {
    fn line(&self, line: u64, reverse: bool) -> u64 {
        let (from, to) = if reverse {
            (&self.to, &self.from)
        } else {
            (&self.from, &self.to)
        };
        let byte = from
            .split_inclusive('\n')
            .take(line.saturating_sub(1) as usize)
            .map(str::len)
            .sum();
        to.as_bytes()[..map_source_byte(&self.edits, to, byte, reverse, false, false)]
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u64
            + 1
    }
}
