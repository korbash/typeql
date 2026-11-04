//! Positions are presentation data. Keep one semantic source anchor and map
//! locations on reads/writes, without invalidating the semantic graph for trivia.
use super::*;
use serde_json::Value;
use typeql_protocol::lua::Tokens;
fn intersects(region: &Region, range: &std::ops::Range<usize>) -> bool {
    if range.is_empty() {
        region.start < range.start && range.start < region.end
    } else {
        region.start < range.end && range.start < region.end
    }
}
fn syntax_ranges(file: &FileRecord) -> Vec<std::ops::Range<usize>> {
    if file.syntax.is_empty() {
        return Vec::new();
    }
    if file.localized {
        return file
            .syntax
            .iter()
            .filter_map(|e| e.operator.clone())
            .collect();
    }
    file.last_good
        .as_deref()
        .zip(file.source.as_deref())
        .and_then(|(before, after)| typeql_protocol::lua::token_edits_recover(before, after))
        .map(|edits| edits.into_iter().map(|e| e.before).collect())
        .unwrap_or_else(|| vec![0..usize::MAX])
}
pub(super) struct Analysis {
    file: FileRecord,
    statements: Vec<typeql_protocol::lua::Statement>,
}
pub(super) struct PositionMap {
    from: String,
    to: String,
    a: Tokens,
    b: Tokens,
    edits: Vec<typeql_protocol::lua::TokenEdit>,
}
impl Store {
    pub(super) fn source_record(&self, path: &str) -> Result<Option<FileRecord>> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
        read!(self, tx, {
            let paths = tx
                .open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(id) = paths
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(None);
            };
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let record = files
                .get(id.value())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|f| decode(f.value()))
                .transpose()?;
            Ok(record)
        })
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
            let paths = tx
                .open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(id) = paths
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(None);
            };
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(file) = files
                .get(id.value())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(None);
            };
            let file: FileRecord = decode(file.value())?;
            let current = self
                .explicit_inputs
                .borrow()
                .as_ref()
                .and_then(|i| i.overlays.get(&path).cloned().flatten())
                .or(file.source);
            let current = self.loaded_sources.borrow().get(&path).cloned().or(current);
            Ok(file.locations_source.zip(current).filter(|(a, b)| a != b))
        })?;
        let map = sources.and_then(|(from, to)| {
            let a = Tokens::recovering(&from)?;
            let b = Tokens::recovering(&to)?;
            {
                let edits =
                    typeql_protocol::lua::token_edits_recover(&from, &to).unwrap_or_default();
                Some(std::sync::Arc::new(PositionMap {
                    from,
                    to,
                    a,
                    b,
                    edits,
                }))
            }
        });
        self.position_cache.borrow_mut().insert(path, map.clone());
        Ok(map)
    }
    pub(super) fn canonical_offset(&self, path: &str, offset: u64) -> Result<u64> {
        let Some(map) = self.sources(path)? else {
            return Ok(offset);
        };
        Ok(map.offset(offset as usize, true, false) as u64)
    }
    pub(super) fn position_metric(
        &self,
        metric: &mut crate::model::Metric,
        original: bool,
    ) -> Result<()> {
        for location in metric
            .annotations
            .definition
            .iter_mut()
            .chain(&mut metric.annotations.source_definition)
            .chain(&mut metric.annotations.materialization_definition)
        {
            if let Some(map) = self.sources(&location.path)? {
                location.line = map.line(location.line.max(0) as u64, original) as i64;
            }
        }
        Ok(())
    }
    pub(super) fn position_definition(&self, value: &mut Value, original: bool) -> Result<()> {
        fn visit(db: &Store, value: &mut Value, original: bool) -> Result<()> {
            match value {
                Value::Object(object) => {
                    if object.get("kind").and_then(Value::as_str) == Some("Literal") {
                        return Ok(());
                    }
                    if let Some(path) = object
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                    {
                        if let Some(map) = db.sources(&path)? {
                            for key in ["line", "last", "first", "start_line", "end_line"] {
                                if let Some(line) = object.get(key).and_then(Value::as_u64) {
                                    object.insert(key.into(), map.line(line, original).into());
                                }
                            }
                            for key in ["start_byte", "end_byte"] {
                                if let Some(byte) = object.get(key).and_then(Value::as_u64) {
                                    object.insert(
                                        key.into(),
                                        (if key == "end_byte" {
                                            map.offset(byte as usize, original, true)
                                        } else {
                                            map.offset(byte as usize, original, false)
                                        } as u64)
                                            .into(),
                                    );
                                }
                            }
                            if object.get("kind").and_then(Value::as_str) == Some("LexicalScope") {
                                if let Some(byte) = object.get("offset").and_then(Value::as_u64) {
                                    object.insert(
                                        "offset".into(),
                                        (map.offset(byte as usize, original, false) as u64).into(),
                                    );
                                }
                            }
                            if let Some(binding) =
                                object.get_mut("binding").and_then(Value::as_object_mut)
                            {
                                for key in [
                                    "start",
                                    "end",
                                    "offset",
                                    "body_start",
                                    "start_byte",
                                    "end_byte",
                                ] {
                                    if let Some(byte) = binding.get(key).and_then(Value::as_u64) {
                                        binding.insert(
                                            key.into(),
                                            (if key == "end" || key == "end_byte" {
                                                map.offset(byte as usize, original, true)
                                            } else {
                                                map.offset(byte as usize, original, false)
                                            } as u64)
                                                .into(),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    for (key, value) in object.iter_mut() {
                        if key != "literals" {
                            visit(db, value, original)?;
                        }
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        visit(db, value, original)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
        visit(self, value, original)
    }
}

// Source inputs are independent leaves of the dependency graph. A model reads
// its declaration's tokens rather than the fingerprint of the whole module.
pub(super) const FILE_OBJECTS: redb::MultimapTableDefinition<u64, u64> =
    redb::MultimapTableDefinition::new("sources.objects");
pub(super) const REGIONS: redb::TableDefinition<u64, &[u8]> =
    redb::TableDefinition::new("sources.regions");
pub(super) const REGION_IDS: redb::TableDefinition<u64, u64> =
    redb::TableDefinition::new("sources.by_object");
pub(super) const REGION_FILES: redb::MultimapTableDefinition<u64, u64> =
    redb::MultimapTableDefinition::new("sources.by_file");
pub(super) const MODULE_FILES: redb::MultimapTableDefinition<u64, u64> =
    redb::MultimapTableDefinition::new("modules.by_file");
pub(super) const SYMBOLS: redb::TableDefinition<u64, &str> =
    redb::TableDefinition::new("sources.symbols");
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Region {
    pub file: u64,
    pub owner: u64,
    pub start: usize,
    pub end: usize,
    pub line: u64,
    #[serde(default)]
    location_byte: Option<usize>,
    pub hash: Option<[u8; 32]>,
}
impl Store {
    pub(super) fn source_symbol(&self, owner: u64, proposed: &str) -> Result<String> {
        self.write(|tx| {
            let mut table = tx
                .open_table(SYMBOLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let previous = table
                .get(owner)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value().to_owned());
            if let Some(previous) = previous {
                return Ok(previous);
            }
            table
                .insert(owner, proposed)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(proposed.to_owned())
        })
    }
    fn index_file_object(&self, file: u64, owner: u64) -> Result<()> {
        self.write(|tx| {
            tx.open_multimap_table(FILE_OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(file, owner)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })
    }
    pub(super) fn region_input(
        &self,
        owner: u64,
        role: Role,
        body: &Value,
        dependencies: &mut Vec<u64>,
    ) -> Result<()> {
        if matches!(role, Role::Binding | Role::Function) {
            if let Some((file, line)) = body["file_id"]
                .as_u64()
                .zip(body["line"].as_u64().or(body["start_line"].as_u64()))
            {
                let path = read!(self, tx, {
                    Ok(tx
                        .open_table(FILE_INPUTS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .get(file)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .map(|r| decode::<FileInput>(r.value()))
                        .transpose()?
                        .map(|r| r.path))
                })?;
                if let Some(path) = path {
                    return self.region_input(
                        owner,
                        Role::Declaration,
                        &serde_json::json!({"definition":{"path":path,"line":line}}),
                        dependencies,
                    );
                }
            }
            return Ok(());
        }
        if role == Role::Definition && body["kind"] == "LexicalScope" {
            if let Some(path) = body["path"].as_str() {
                if let Some(file) = self.source_record(path)? {
                    self.index_file_object(file.id, owner)?;
                }
            }
        }
        let location = match role {
            Role::Definition => match body["kind"].as_str() {
                Some("Dimension") => Some(&body["definition"]),
                Some("Expression") => Some(&body["syntax"]["definition"]),
                Some("Function") => Some(body),
                _ => None,
            },
            Role::Declaration => Some(&body["definition"]),
            _ => None,
        };
        let Some((path, line)) =
            location.and_then(|l| Some((l["path"].as_str()?, l["line"].as_u64()?)))
        else {
            return Ok(());
        };
        if let Some(file) = self.file_cache.borrow().get(path).copied() {
            self.index_file_object(file, owner)?;
        }
        let cached = self.source_analysis.borrow().get(path).cloned();
        let analysis = match cached {
            Some(analysis) => analysis,
            None => {
                let Some(file) = self.source_record(path)? else {
                    return Ok(());
                };
                let Some(source) = file.locations_source.as_deref().or(file.source.as_deref())
                else {
                    return Ok(());
                };
                let Some(statements) = typeql_protocol::lua::statements(source) else {
                    return Ok(());
                };
                let analysis = std::sync::Arc::new(Analysis { file, statements });
                self.source_analysis
                    .borrow_mut()
                    .insert(path.into(), analysis.clone());
                analysis
            }
        };
        let file = &analysis.file;
        self.index_file_object(file.id, owner)?;
        let source = file
            .locations_source
            .as_deref()
            .or(file.source.as_deref())
            .unwrap();
        let statements = &analysis.statements;
        let name = if body["identity"] == true {
            Some("identity")
        } else if role == Role::Definition && body["kind"] == "Dimension" {
            Some("name")
        } else {
            body["name"].as_str()
        };
        let matching = statements
            .iter()
            .filter(|s| s.first_line <= line as usize && s.last_line >= line as usize);
        let named = matching
            .clone()
            .filter(|s| s.name.as_deref() == name && name.is_some())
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
                s.name.as_deref() == name
                    && name.is_some()
                    && s.start >= parent.start
                    && s.end <= parent.end
            });
            let first = fields.next()?;
            fields.next().is_none().then_some(first)
        });
        let Some(statement) = named.or(nested).or(enclosing) else {
            return Ok(());
        };
        let code = &source[statement.start..statement.end];
        let hash = Some(Sha256::digest(typeql_protocol::lua::fingerprint(code).as_bytes()).into());
        let existing = read!(self, tx, {
            Ok(tx
                .open_table(REGION_IDS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(owner)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })?;
        let id = existing.unwrap_or(self.identity("source-region", &owner, false)?);
        let region = Region {
            file: file.id,
            owner,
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
            hash,
        };
        let bytes = encode(&region)?;
        let same = read!(self, tx, {
            Ok(tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|r| r.value() == bytes.as_slice()))
        })?;
        if !same {
            self.write(|tx| {
                tx.open_table(REGIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(id, bytes.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(REGION_IDS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(owner, id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_multimap_table(REGION_FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(file.id, id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(())
            })?;
        }
        dependencies.retain(|v| *v != file.id);
        dependencies.push(id);
        Ok(())
    }
    /// Select graph roots before invoking Lua. A change outside every observed
    /// declaration invalidates the file and every declaration input in it.
    pub(super) fn source_changes(
        &self,
        file: &FileRecord,
        next: Option<&str>,
        persist: bool,
    ) -> Result<Vec<u64>> {
        if let Some(recovery) = next
            .map(|s| {
                typeql_protocol::lua::recover(
                    file.last_good.as_deref().or(file.source.as_deref()),
                    s,
                )
            })
            .filter(|r| r.localized && !r.errors.is_empty())
        {
            let mut executable = file.clone();
            executable.source = file.last_good.clone().or(file.source.clone());
            executable.locations_source = executable.source.clone();
            let roots =
                self.source_changes(&executable, recovery.runtime_source.as_deref(), persist)?;
            let marked = read!(self, tx, {
                let mut owners = Vec::new();
                let regions = tx
                    .open_table(REGIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for entry in tx
                    .open_multimap_table(REGION_FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(file.id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let id = entry
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .value();
                    if let Some(row) = regions
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    {
                        let region: Region = decode(row.value())?;
                        if recovery.errors.iter().any(|e| {
                            e.previous
                                .as_ref()
                                .is_some_and(|op| op.start <= region.start && region.end <= op.end)
                        }) {
                            owners.push(region.owner);
                        }
                    }
                }
                for entry in tx
                    .open_multimap_table(MODULE_FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(file.id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    owners.push(
                        entry
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    );
                }
                Ok(owners)
            })?;
            self.write(|tx| {
                for id in marked {
                    tx.set_readiness(id, State::Stale)?;
                }
                Ok(())
            })?;
            return Ok(roots);
        }
        let (mut regions, mut function_intervals) = read!(self, tx, {
            let ids = tx
                .open_multimap_table(REGION_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let table = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut regions = Vec::new();
            let mut function_intervals = HashSet::new();
            for id in ids
                .get(file.id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let id = id
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .value();
                if let Some(row) = table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let region: Region = decode(row.value())?;
                    let function = objects
                        .inspect(region.owner, |bytes| {
                            let role = record_field::<Role>(bytes, "role")
                                .map_err(|e| redb::StorageError::Corrupted(e.to_string()))?
                                .map(|v| v.0);
                            Ok(role == Some(Role::Function)
                                || role == Some(Role::Definition)
                                    && decode::<Record<Value>>(bytes)
                                        .map_err(|e| redb::StorageError::Corrupted(e.to_string()))?
                                        .body["kind"]
                                        == "Function")
                        })
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .unwrap_or(false);
                    if function {
                        function_intervals.insert((region.start, region.end));
                    }
                    regions.push((id, region));
                }
            }
            Ok((regions, function_intervals))
        })?;
        if let Some((canonical, active)) = file
            .locations_source
            .as_deref()
            .zip(file.source.as_deref())
            .filter(|(a, b)| a != b)
        {
            if let Some((a, b)) = Tokens::parse(canonical)
                .zip(Tokens::parse(active))
                .filter(|(a, b)| a.hash == b.hash)
            {
                function_intervals = function_intervals
                    .into_iter()
                    .map(|(start, end)| (a.map_byte(&b, start), a.map_end_byte(&b, end)))
                    .collect();
                for (_, r) in &mut regions {
                    r.start = a.map_byte(&b, r.start);
                    r.end = a.map_end_byte(&b, r.end);
                    r.location_byte = r.location_byte.map(|byte| a.map_byte(&b, byte));
                }
            }
        }
        let edits = (if file.syntax.is_empty() {
            file.source.as_deref()
        } else {
            file.last_good.as_deref()
        })
        .zip(next)
        .and_then(|(a, b)| typeql_protocol::lua::token_edits_recover(a, b));
        if edits.as_ref().is_some_and(Vec::is_empty) {
            return Ok(Vec::new());
        }
        let recovery = next.map(|s| {
            typeql_protocol::lua::recover(file.last_good.as_deref().or(file.source.as_deref()), s)
        });
        let broken = recovery.as_ref().is_some_and(|r| !r.errors.is_empty());
        let mut outside = edits.is_none();
        let mut roots = HashSet::new();
        if let Some(edits) = &edits {
            for edit in edits {
                if recovery.as_ref().is_some_and(|r| {
                    r.localized
                        && r.errors.iter().any(|e| {
                            e.operator.as_ref().is_some_and(|op| {
                                op.start <= edit.after.start && edit.after.end <= op.end
                            })
                        })
                }) {
                    continue;
                }
                let matched = regions.iter().filter(|(_, r)| {
                    r.start <= edit.before.start
                        && r.end >= edit.before.end
                        && (if edit.before.is_empty() {
                            r.start < edit.before.start && edit.before.start < r.end
                        } else {
                            edit.before.start < r.end
                        })
                });
                let mut found = false;
                for (id, region) in matched {
                    roots.insert(*id);
                    // A callable's enclosing interval records its code input.
                    // It must not hide a helper/guard/loop edit outside the
                    // actual declaration intervals inside that callable.
                    found |= !function_intervals.contains(&(region.start, region.end));
                }
                outside |= !found;
            }
        }
        // Module exports must be refreshed, even when individual declarations
        // can be selected narrowly. Other modules depend on output identities.
        let modules = read!(self, tx, {
            tx.open_multimap_table(MODULE_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(file.id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|id| {
                    id.map(|v| v.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        if !broken
            && !modules.is_empty()
            && next.is_some_and(|source| {
                !typeql_protocol::lua::module_policy(source)
                    .conservative
                    .is_empty()
            })
        {
            outside = true;
        }
        if broken {
            self.write(|tx| {
                for (_, region) in &regions {
                    if edits
                        .as_ref()
                        .is_none_or(|edits| edits.iter().any(|e| intersects(region, &e.before)))
                    {
                        tx.set_readiness(region.owner, State::Stale)?;
                    }
                }
                for id in modules {
                    tx.set_readiness(id, State::Stale)?;
                }
                Ok(())
            })?;
            // Execution keeps last-good values. A syntax-only change cannot
            // invalidate consumers of those unchanged values.
            return Ok(Vec::new());
        }
        roots.extend(modules);
        if outside {
            roots.insert(file.id);
            roots.extend(regions.iter().map(|(id, _)| *id));
        }
        if persist {
            let changes = edits.as_ref();
            let map = |byte: usize, end: bool, empty: bool| {
                let mut delta = 0isize;
                for e in changes.into_iter().flatten() {
                    if byte < e.before.start {
                        break;
                    }
                    if e.before.is_empty() && byte == e.before.start {
                        return if empty {
                            if end {
                                e.after.end
                            } else {
                                e.after.start
                            }
                        } else if end {
                            e.after.start
                        } else {
                            e.after.end
                        };
                    }
                    if byte == e.before.end {
                        return e.after.end;
                    }
                    if byte < e.before.end {
                        return if end { e.after.end } else { e.after.start };
                    }
                    delta += e.after.len() as isize - e.before.len() as isize;
                }
                byte.saturating_add_signed(delta)
            };
            self.write(|tx| {
                let mut table = tx
                    .open_table(REGIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for (id, mut region) in regions {
                    let empty = region.start == region.end;
                    region.start = map(region.start, false, empty);
                    region.end = map(region.end, true, empty);
                    let location = map(region.location_byte.unwrap_or(region.start), false, false);
                    region.location_byte = Some(location);
                    region.line = next.map_or(region.line, |s| {
                        s[..location.min(s.len())]
                            .bytes()
                            .filter(|b| *b == b'\n')
                            .count() as u64
                            + 1
                    });
                    region.hash = next
                        .and_then(|s| s.get(region.start..region.end))
                        .map(|code| {
                            Sha256::digest(typeql_protocol::lua::fingerprint(code).as_bytes())
                                .into()
                        });
                    if outside && roots.contains(&id) {
                        // An untracked helper can affect any declaration whose
                        // own tokens stayed identical. Force the module's unit
                        // to supply a new proof, rather than reviving it early.
                        region.hash = Some(
                            Sha256::digest(encode(&(
                                region.hash,
                                next.map(typeql_protocol::lua::fingerprint),
                            ))?)
                            .into(),
                        );
                    }
                    table
                        .insert(id, encode(&region)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                Ok(())
            })?;
        }
        Ok(roots.into_iter().collect())
    }
}

impl Store {
    fn native_source_path(&self, file: Option<u64>) -> Result<Option<String>> {
        let Some(file) = file else {
            return Ok(None);
        };
        read!(self, tx, {
            Ok(tx
                .open_table(FILE_INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(file)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| decode::<FileInput>(r.value()))
                .transpose()?
                .map(|r| r.path))
        })
    }
    pub(super) fn position_native_binding(&self, row: &mut Binding, original: bool) -> Result<()> {
        let Some(path) = self.native_source_path(row.file_id)? else {
            return Ok(());
        };
        let mut value = serde_json::json!({"path":path,"line":row.line,"start_byte":row.start_byte,"end_byte":row.end_byte});
        self.position_definition(&mut value, original)?;
        row.line = value["line"].as_u64();
        row.start_byte = value["start_byte"].as_u64();
        row.end_byte = value["end_byte"].as_u64();
        Ok(())
    }
    pub(super) fn position_native_function(
        &self,
        row: &mut Function,
        original: bool,
    ) -> Result<()> {
        let Some(path) = self.native_source_path(row.file_id)? else {
            return Ok(());
        };
        let mut value =
            serde_json::json!({"path":path,"start_line":row.start_line,"end_line":row.end_line});
        self.position_definition(&mut value, original)?;
        row.start_line = value["start_line"].as_u64();
        row.end_line = value["end_line"].as_u64();
        Ok(())
    }
}

#[cfg(test)]
mod propagation_tests {
    use super::*;
    #[test]
    fn trivia_updates_native_binding_bytes_and_function_line_ranges_without_model_writes() {
        let path = std::env::temp_dir().join(format!(
            "typeql-native-positions-{}.lua",
            std::process::id()
        ));
        let before = "local function f()\n return 1\nend\nlocal x=f()\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        db.file(&path.to_string_lossy(), None).unwrap();
        let end = before.find("\nlocal x").unwrap() as u64;
        let id=db.evaluate(&serde_json::json!({"method":"bind","scope_id":999,"name":"f","path":path,"function":true,"start_line":1,"end_line":3,"line":1,"start_byte":0,"end_byte":end})).unwrap().as_u64().unwrap();
        let binding: Binding = db.load(Role::Binding, &id).unwrap().unwrap();
        let function_id = binding.target_id;
        let binding_bytes = db.record_bytes(Role::Binding, &id).unwrap();
        let function_bytes = db.record_bytes(Role::Function, &function_id).unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        db.reset_request();
        let prefix = "-- heading\n";
        std::fs::write(&path, format!("{prefix}{before}")).unwrap();
        db.file(&path.to_string_lossy(), None).unwrap();
        let binding: Binding = db.load(Role::Binding, &id).unwrap().unwrap();
        let function: Function = db.load(Role::Function, &function_id).unwrap().unwrap();
        assert_eq!(
            (binding.line, binding.start_byte, binding.end_byte),
            (
                Some(2),
                Some(prefix.len() as u64),
                Some(end + prefix.len() as u64)
            )
        );
        assert_eq!((function.start_line, function.end_line), (Some(2), Some(4)));
        assert_eq!(db.record_bytes(Role::Binding, &id).unwrap(), binding_bytes);
        assert_eq!(
            db.record_bytes(Role::Function, &function_id).unwrap(),
            function_bytes
        );
        assert_eq!(db.stats()["object_writes"], 0);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn table_field_tokens_select_the_observed_named_declaration() {
        let path =
            std::env::temp_dir().join(format!("typeql-field-regions-{}.lua", std::process::id()));
        let before="local Model=p:dimension {name='Model',metrics={\n a=tq.returns(tq.String),\n b=tq.returns(tq.String),\n}}\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        let file = db.file(&path.to_string_lossy(), None).unwrap();
        let mut ids = Vec::new();
        for name in ["a", "b"] {
            let id = db.allocate().unwrap();
            db.save(Role::Declaration,&id,&serde_json::json!({"project":900,"name":name,"definition":{"path":path,"line":1},"domain":"1","result":"1"})).unwrap();
            ids.push(id);
        }
        let record = db.source_record(&path.to_string_lossy()).unwrap().unwrap();
        let roots = db
            .source_changes(
                &record,
                Some(&before.replace("b=tq.returns(tq.String)", "b=tq.returns(tq.Bool)")),
                false,
            )
            .unwrap();
        assert!(!roots.contains(&file));
        db.invalidate(&roots).unwrap();
        assert!(!db.invalidated(ids[0]).unwrap());
        assert!(db.invalidated(ids[1]).unwrap());
        let after = before.replace(" a=tq.returns(tq.String),\n", "");
        db.source_changes(&record, Some(&after), true).unwrap();
        let mut location = serde_json::json!({"path":path,"line":1});
        db.position_owner_line(ids[1], &mut location).unwrap();
        assert_eq!(
            location["line"], 1,
            "the caller location precedes its nested field interval"
        );
        std::fs::remove_file(path).unwrap();
    }
    fn binding(db: &Store, file: u64, line: u64, target: u64) -> u64 {
        let id = db.allocate().unwrap();
        db.save(
            Role::Binding,
            &id,
            &Binding {
                scope_id: 999,
                name: format!("m{line}"),
                target_id: target,
                file_id: Some(file),
                start_byte: None,
                end_byte: None,
                line: Some(line),
                doc: None,
            },
        )
        .unwrap();
        id
    }
    #[test]
    fn token_edits_select_one_declaration_and_its_transitive_dependents() {
        let path = std::env::temp_dir().join(format!(
            "typeql-source-regions-{}-{:?}.lua",
            std::process::id(),
            std::thread::current().id()
        ));
        let before = "model:metric('a',1)\nmodel:metric('b',2)\nmodel:metric('c',3)\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        let file = db.file(&path.to_string_lossy(), None).unwrap();
        let first = binding(&db, file, 1, 900);
        let dependent = binding(&db, file, 2, first);
        let independent = binding(&db, file, 3, 901);
        let record = db.source_record(&path.to_string_lossy()).unwrap().unwrap();
        let roots = db
            .source_changes(&record, Some(&before.replace("'a',1", "'a',9")), false)
            .unwrap();
        assert!(
            !roots.contains(&file),
            "an interior token edit must not invalidate the entire file"
        );
        db.invalidate(&roots).unwrap();
        assert!(db.invalidated(first).unwrap());
        assert!(db.invalidated(dependent).unwrap());
        assert!(!db.invalidated(independent).unwrap());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn trivia_marks_nothing_and_semantic_helper_edits_mark_every_declaration() {
        let path = std::env::temp_dir().join(format!(
            "typeql-source-fallback-{}-{:?}.lua",
            std::process::id(),
            std::thread::current().id()
        ));
        let before = "local helper=1\nmodel:metric('a',helper)\nmodel:metric('b',helper)\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        let file = db.file(&path.to_string_lossy(), None).unwrap();
        let first = binding(&db, file, 2, 900);
        let second = binding(&db, file, 3, 901);
        let record = db.source_record(&path.to_string_lossy()).unwrap().unwrap();
        assert!(db
            .source_changes(&record, Some(&format!("-- trivia\n{before}")), false)
            .unwrap()
            .is_empty());
        for after in [Some(before.replace("helper=1", "helper=2")), None] {
            let roots = db.source_changes(&record, after.as_deref(), false).unwrap();
            assert!(roots.contains(&file));
            db.invalidate(&roots).unwrap();
            assert!(db.invalidated(first).unwrap() && db.invalidated(second).unwrap());
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn an_enclosing_callable_does_not_mask_a_helper_edit_between_declarations() {
        let path = std::env::temp_dir().join(format!(
            "typeql-enclosing-region-{}.lua",
            std::process::id()
        ));
        let before = "return function(model)\nlocal helper=1\nmodel:metric('a',helper)\nmodel:metric('b',helper)\nend\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        let file = db.file(&path.to_string_lossy(), None).unwrap();
        let callable = db.allocate().unwrap();
        db.save(Role::Definition, &callable, &serde_json::json!({"kind":"Function","path":path,"line":1,"last":5,"captures":[],"literals":{}})).unwrap();
        let first = binding(&db, file, 3, 900);
        let second = binding(&db, file, 4, 901);
        let record = db.source_record(&path.to_string_lossy()).unwrap().unwrap();
        let roots = db
            .source_changes(
                &record,
                Some(&before.replace("helper=1", "helper=2")),
                false,
            )
            .unwrap();
        assert!(
            roots.contains(&file),
            "the callable interval is not a declaration boundary"
        );
        db.invalidate(&roots).unwrap();
        assert!(db.invalidated(first).unwrap() && db.invalidated(second).unwrap());
        std::fs::remove_file(path).unwrap();
    }
}

impl Store {
    pub(super) fn position_owner_line(&self, owner: u64, location: &mut Value) -> Result<()> {
        read!(self, tx, {
            let inputs = tx
                .open_table(REGION_IDS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if let Some(input) = inputs
                .get(owner)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                if let Some(region) = tx
                    .open_table(REGIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(input.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    location["line"] = decode::<Region>(region.value())?.line.into();
                }
            }
            Ok(())
        })
    }
    pub(super) fn source_identity(
        &self,
        kind: &str,
        parts: &Value,
        ordinal: u64,
    ) -> Result<Option<u64>> {
        let Some((path, line)) = parts["path"].as_str().zip(parts["line"].as_u64()) else {
            return Ok(None);
        };
        let Some(file) = self.source_record(path)? else {
            return Ok(None);
        };
        read!(self, tx, {
            let index = tx
                .open_multimap_table(REGION_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let regions = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut candidates = Vec::new();
            for input in index
                .get(file.id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let input = input
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .value();
                let Some(bytes) = regions
                    .get(input)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                let region: Region = decode(bytes.value())?;
                if region.line != line {
                    continue;
                }
                let Some(bytes) = objects
                    .get(region.owner)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                let role = record_field::<Role>(bytes.value(), "role")?.map(|v| v.0);
                if kind == "declaration" {
                    if role != Some(Role::Declaration) {
                        continue;
                    }
                    let row: Record<Value> = decode(bytes.value())?;
                    if row.body["name"] == parts["name"] && row.body["project"] == parts["project"]
                    {
                        candidates.push(region.owner);
                    }
                } else {
                    if role != Some(Role::Definition) {
                        continue;
                    }
                    let row: Record<Value> = decode(bytes.value())?;
                    if row.body["kind"] != "Dimension"
                        || row.body["alias"] == true
                        || row.body["name"] != parts["name"]
                    {
                        continue;
                    }
                    if let Some(project) = parts["project"].as_u64() {
                        let Some(owner) = row.body["owner"]["project"].as_u64() else {
                            continue;
                        };
                        let Some(owner) = objects
                            .get(owner)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        else {
                            continue;
                        };
                        if decode::<Record<Value>>(owner.value())?.body["native_id"] != project {
                            continue;
                        }
                    }
                    if let Some(serial) = row.body["key"]
                        .as_str()
                        .and_then(|key| key.strip_prefix('a'))
                        .and_then(|key| key.parse().ok())
                    {
                        candidates.push(serial);
                    }
                }
            }
            candidates.sort_unstable();
            candidates.dedup();
            Ok(candidates.get(ordinal as usize).copied())
        })
    }
}

impl Store {
    pub(super) fn syntax_state(&self, path: &str) -> Result<Value> {
        let Some(file) = self.source_record(path)? else {
            return Ok(serde_json::json!({}));
        };
        Ok(
            serde_json::json!({"last_good_source":file.last_good,"runtime_source": if file.syntax.is_empty() || file.localized { file.last_good.as_ref().or(file.source.as_ref()) } else { None }, "errors":file.syntax,"localized":file.localized}),
        )
    }
    pub(super) fn mark_syntax(&self, path: &str) -> Result<()> {
        let Some(file) = self.source_record(path)? else {
            return Ok(());
        };
        if file.syntax.is_empty() {
            return Ok(());
        }
        let failed = syntax_ranges(&file);
        let owners = read!(self, tx, {
            let regions = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let files = tx
                .open_multimap_table(REGION_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut owners = Vec::new();
            for id in files
                .get(file.id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let id = id
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .value();
                if let Some(row) = regions
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let region: Region = decode(row.value())?;
                    if failed.iter().any(|range| intersects(&region, range)) {
                        owners.push(region.owner);
                    }
                }
            }
            Ok(owners)
        })?;
        self.write(|tx| {
            for id in owners {
                tx.set_readiness(id, State::Stale)?;
            }
            Ok(())
        })
    }
}
impl Store {
    pub(super) fn syntax_failed(&self, id: u64) -> Result<bool> {
        read!(self, tx, {
            let index = tx
                .open_table(REGION_IDS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(region) = index
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(false);
            };
            let regions = tx
                .open_table(REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(row) = regions
                .get(region.value())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(false);
            };
            let region: Region = decode(row.value())?;
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(row) = files
                .get(region.file)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(false);
            };
            let file: FileRecord = decode(row.value())?;
            Ok(syntax_ranges(&file)
                .iter()
                .any(|range| intersects(&region, range)))
        })
    }
}

#[cfg(test)]
mod syntax_signal_tests {
    use super::*;
    #[test]
    fn a_broken_operator_hides_its_declaration_without_marking_its_descendants() {
        let path =
            std::env::temp_dir().join(format!("typeql-syntax-signal-{}.lua", std::process::id()));
        let before = "core.a=foo.value\ncore.b=1\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        db.file(&path.to_string_lossy(), None).unwrap();
        let mut ids = Vec::new();
        for (line, name) in [(1, "a"), (2, "b")] {
            let id = db.allocate().unwrap();
            db.save(Role::Declaration,&id,&serde_json::json!({"project":900,"name":name,"definition":{"path":path,"line":line},"domain":"1","result":"1"})).unwrap();
            ids.push(id);
        }
        let descendant = db.allocate().unwrap();
        db.save(Role::Metric, &descendant, &"last good".to_owned())
            .unwrap();
        db.extend_dependencies(descendant, &[ids[0]]).unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        db.signal_buffers(
            &[(
                path.to_string_lossy().into_owned(),
                Some("core.a=foo.\ncore.b=1\n".into()),
            )]
            .into(),
        )
        .unwrap();
        assert!(db.invalidated(ids[0]).unwrap());
        assert!(!db.invalidated(ids[1]).unwrap());
        assert!(!db.invalidated(descendant).unwrap());
        std::fs::remove_file(path).unwrap();
    }
}

impl PositionMap {
    fn offset(&self, byte: usize, reverse: bool, end: bool) -> usize {
        let (a, b) = if reverse {
            (&self.b, &self.a)
        } else {
            (&self.a, &self.b)
        };
        if a.hash == b.hash {
            return if end {
                a.map_end_byte(b, byte)
            } else {
                a.map_byte(b, byte)
            };
        }
        let mut delta = 0isize;
        for edit in &self.edits {
            let (from, to) = if reverse {
                (&edit.after, &edit.before)
            } else {
                (&edit.before, &edit.after)
            };
            if byte < from.start {
                break;
            }
            if byte <= from.end {
                return if end || byte == from.end {
                    to.end
                } else {
                    to.start
                };
            }
            delta += to.len() as isize - from.len() as isize;
        }
        byte.saturating_add_signed(delta)
    }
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
        to.as_bytes()[..self.offset(byte, reverse, false).min(to.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u64
            + 1
    }
}
