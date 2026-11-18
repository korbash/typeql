//! Positions are presentation data. Keep one semantic source anchor and map
//! locations on reads/writes, without invalidating the semantic graph for trivia.
use super::*;
use serde_json::Value;
use typeql_protocol::lua::Tokens;
fn effective_documentation(explicit: &Value, tokens: &Tokens, line: usize) -> Value {
    if explicit.is_string() { explicit.clone() }
    else { tokens.documentation.get(&line).cloned().map(Value::String).unwrap_or(Value::Null) }
}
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
    tokens: Tokens,
}
pub(super) struct PositionMap {
    from: String,
    to: String,
    a: Tokens,
    b: Tokens,
    edits: Vec<typeql_protocol::lua::TokenEdit>,
}
impl Store {
    fn analyze_source(&self, path: &str) -> Result<Option<std::sync::Arc<Analysis>>> {
        if let Some(analysis) = self.source_analysis.borrow().get(path).cloned() { return Ok(Some(analysis)); }
        let Some(file) = self.source_record(path)? else { return Ok(None) };
        let Some(source) = file.locations_source.as_deref().or(file.source.as_deref()) else { return Ok(None) };
        let Some(statements) = typeql_protocol::lua::statements(source) else { return Ok(None) };
        let Some(tokens) = Tokens::parse(source) else { return Ok(None) };
        let analysis = std::sync::Arc::new(Analysis {file, statements, tokens});
        self.source_analysis.borrow_mut().insert(path.into(), analysis.clone());
        Ok(Some(analysis))
    }
    pub(crate) fn name_documentation(&self, location: &Value, explicit: &Value) -> Result<Value> {
        if explicit.is_string() { return Ok(explicit.clone()); }
        let Some((path, line)) = location["path"].as_str().zip(location["line"].as_u64()) else { return Ok(Value::Null) };
        let Some(analysis) = self.analyze_source(path)? else { return Ok(Value::Null) };
        Ok(effective_documentation(explicit, &analysis.tokens, line as usize))
    }
    /// A trivia save updates only existing Name metadata. Reuse saved module
    /// outputs and source regions; no declaration execution or name-table scan.
    pub(super) fn refresh_name_documentation(&self, file: &FileRecord, next: Option<&str>, tokens: Option<&Tokens>) -> Result<()> {
        let Some((before, after)) = file.source.as_deref().zip(next) else { return Ok(()) };
        let Some((a, b)) = Tokens::parse(before).zip(tokens) else { return Ok(()) };
        if a.hash != b.hash { return Ok(()) }
        let starts = std::iter::once(0).chain(before.match_indices('\n').map(|(i,_)| i+1)).collect::<Vec<_>>();
        let next_starts = std::iter::once(0).chain(after.match_indices('\n').map(|(i,_)| i+1)).collect::<Vec<_>>();
        for key in self.source_export_names(&file.path)? {
            let mut candidates = self.cell_candidates(&key.namespace,&key.storage_name())?;
            let mut changed = false;
            for candidate in &mut candidates {
                let location = &candidate.metadata["definition"];
                if location["path"].as_str() != Some(file.path.as_str()) { continue }
                let Some(line) = location["line"].as_u64() else { continue };
                let Some(byte) = starts.get(line.saturating_sub(1) as usize) else { continue };
                let byte = a.map_byte(b, *byte).min(after.len());
                let line = next_starts.partition_point(|start| *start <= byte);
                let doc = effective_documentation(&candidate.metadata["explicit_doc"], b, line);
                if candidate.metadata["doc"] != doc { candidate.metadata["doc"] = doc; changed = true; }
            }
            if changed { self.cell_update_name_metadata(&key, candidates)?; }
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
        if !file.syntax.is_empty() {
            return Ok(file
                .last_good
                .as_deref()
                .map(typeql_protocol::lua::module_policy)
                .unwrap_or_else(|| typeql_protocol::lua::ModulePolicy {
                    conservative: vec!["source unavailable".into()],
                    ..Default::default()
                }));
        }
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

/// Source ownership is canonical; the file multimap is its navigation index.
pub(super) const REGIONS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("regions");
pub(super) const REGION_FILES: redb::MultimapTableDefinition<&str, &[u8]> =
    redb::MultimapTableDefinition::new("regions.by_file");
pub(super) const SYMBOLS: redb::TableDefinition<u64, &str> =
    redb::TableDefinition::new("sources.symbols");
#[derive(Clone, Serialize, Deserialize)]
pub(super) enum RegionOwner {
    Object(u64),
    Name { #[serde(with="region_name")] key: CellNameKey, declared_by: String },
}
mod region_name {
    use super::*;
    pub(super) fn serialize<S:serde::Serializer>(key:&CellNameKey,serializer:S)->std::result::Result<S::Ok,S::Error> {
        (&key.namespace,&key.name,&key.domain).serialize(serializer)
    }
    pub(super) fn deserialize<'de,D:serde::Deserializer<'de>>(deserializer:D)->std::result::Result<CellNameKey,D::Error> {
        let (namespace,name,domain)=<(String,String,Option<String>)>::deserialize(deserializer)?;
        Ok(CellNameKey{namespace,name,domain})
    }
}
pub(super) fn region_key(owner: &RegionOwner) -> Result<Vec<u8>> {
    rmp_serde::to_vec(owner).map_err(|e|crate::CoreError::Storage(e.to_string()))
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
    pub(super) fn regions_for_file(&self, path: &str) -> Result<Vec<(Vec<u8>, Region)>> {
        read!(self, tx, {
            let regions = tx.open_table(REGIONS).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = Vec::new();
            for owner in tx.open_multimap_table(REGION_FILES).map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(path).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                let owner = owner.map_err(|e| crate::CoreError::Storage(e.to_string()))?.value().to_vec();
                if let Some(region) = regions.get(owner.as_slice()).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                    rows.push((owner, decode(region.value())?));
                }
            }
            Ok(rows)
        })
    }
    pub(super) fn record_region(
        &self,
        owner: u64,
        role: Role,
        body: &Value,
    ) -> Result<()> {
        self.record_owned_region(RegionOwner::Object(owner),role,body)
    }
    pub(in crate::storage) fn record_name_region(&self,key:&CellNameKey,value:&CellName)->Result<()> {
        let mut body=serde_json::json!({"name":key.name,"definition":value.metadata["definition"]});
        self.position_definition(&mut body,true)?;
        self.record_owned_region(RegionOwner::Name{key:key.clone(),declared_by:value.metadata["declared_by"].as_str().unwrap_or("").into()},Role::Declaration,&body)
    }
    pub(in crate::storage) fn remove_name_region(&self,key:&CellNameKey,declared_by:&str)->Result<()> {
        let owner=region_key(&RegionOwner::Name{key:key.clone(),declared_by:declared_by.into()})?;
        self.write(|tx| {
            let region=tx.open_table(REGIONS).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                .remove(owner.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                .map(|row|decode::<Region>(row.value())).transpose()?;
            if let Some(region)=region {tx.open_multimap_table(REGION_FILES).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                .remove(region.file.as_str(),owner.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;}
            Ok(())
        })
    }
    fn record_owned_region(&self,owner:RegionOwner,role:Role,body:&Value)->Result<()> {
        if matches!(role, Role::Binding | Role::Function) {
            if let Some((file, line)) = body["file_id"]
                .as_u64()
                .zip(body["line"].as_u64().or(body["start_line"].as_u64()))
            {
                let path = self.native_source_path(Some(file))?;
                if let Some(path) = path {
                    return self.record_owned_region(
                        owner,
                        Role::Declaration,
                        &serde_json::json!({"definition":{"path":path,"line":line}}),
                    );
                }
            }
            return Ok(());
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
        let Some(analysis) = self.analyze_source(path)? else { return Ok(()) };
        let file = &analysis.file;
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
        let owner_key=region_key(&owner)?;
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
        let bytes = rmp_serde::to_vec(&region).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
        self.write(|tx| {
            let mut regions=tx.open_table(REGIONS).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
            let old=regions.get(owner_key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                .map(|row| row.value().to_vec());
            if old.as_deref() == Some(bytes.as_slice()) { return Ok(()) }
            if let Some(old)=old.map(|bytes|decode::<Region>(&bytes)).transpose()? {
                if old.file!=file.path {tx.open_multimap_table(REGION_FILES).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                    .remove(old.file.as_str(),owner_key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;}
            }
            regions.insert(owner_key.as_slice(),bytes.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
            tx.open_multimap_table(REGION_FILES).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                .insert(file.path.as_str(),owner_key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        Ok(())
    }
    /// Remap saved regions after code edits. This only updates source coordinates;
    /// semantic changes propagate through the immutable Cell and Name users.
    pub(super) fn update_source_regions(&self, file: &FileRecord, next: Option<&str>) -> Result<()> {
        let mut regions = self.regions_for_file(&file.path)?;
        if let Some((a, b)) = file.locations_source.as_deref().zip(file.source.as_deref())
            .filter(|(a, b)| a != b)
            .and_then(|(a, b)| Tokens::parse(a).zip(Tokens::parse(b)))
            .filter(|(a, b)| a.hash == b.hash)
        {
            for (_, region) in &mut regions {
                region.start = a.map_byte(&b, region.start);
                region.end = a.map_end_byte(&b, region.end);
                region.location_byte = region.location_byte.map(|byte| a.map_byte(&b, byte));
            }
        }
        let recovery = next.map(|text| typeql_protocol::lua::recover(file.last_good.as_deref().or(file.source.as_deref()), text));
        let next = recovery.as_ref().and_then(|r| r.runtime_source.as_deref()).or(next);
        let edits = file.last_good.as_deref().or(file.source.as_deref()).zip(next)
            .and_then(|(before, after)| typeql_protocol::lua::token_edits_recover(before, after));
        let map = |byte: usize, end: bool, empty: bool| {
            let mut delta = 0isize;
            for edit in edits.iter().flatten() {
                if byte < edit.before.start { break; }
                if edit.before.is_empty() && byte == edit.before.start {
                    return if empty { if end { edit.after.end } else { edit.after.start } }
                        else if end { edit.after.start } else { edit.after.end };
                }
                if byte == edit.before.end { return edit.after.end; }
                if byte < edit.before.end { return if end { edit.after.end } else { edit.after.start }; }
                delta += edit.after.len() as isize - edit.before.len() as isize;
            }
            byte.saturating_add_signed(delta)
        };
        self.write(|tx| {
            let mut table = tx.open_table(REGIONS).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for (id, mut region) in regions {
                let empty = region.start == region.end;
                let location = map(region.location_byte.unwrap_or(region.start), false, false);
                region.start = map(region.start, false, empty);
                region.end = map(region.end, true, empty);
                region.location_byte = Some(location);
                region.line = next.map_or(region.line, |source| source[..location.min(source.len())].bytes().filter(|b| *b == b'\n').count() as u64 + 1);
                table.insert(id.as_slice(), rmp_serde::to_vec(&region).map_err(|e|crate::CoreError::Storage(e.to_string()))?.as_slice()).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }

}

impl Store {
    pub(crate) fn native_source_path(&self, file: Option<u64>) -> Result<Option<String>> {
        let Some(file) = file else {
            return Ok(None);
        };
        if let Some(path)=self.file_cache.borrow().iter().find_map(|(path,id)|(*id==file).then(||path.clone())) {return Ok(Some(path))}
        Ok(self.input_files()?.into_iter().find(|input| input.id == file).map(|input| input.path))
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
        db.file(&path.to_string_lossy()).unwrap();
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
        db.file(&path.to_string_lossy()).unwrap();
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
        let file = db.file(&path.to_string_lossy()).unwrap();
        let mut ids = Vec::new();
        for name in ["a", "b"] {
            let id = db.allocate().unwrap();
            db.save(Role::Declaration,&id,&serde_json::json!({"project":900,"name":name,"definition":{"path":path,"line":1},"domain":"1","result":"1"})).unwrap();
            ids.push(id);
        }
        let record = db.source_record(&path.to_string_lossy()).unwrap().unwrap();
        let after = before.replace(" a=tq.returns(tq.String),\n", "");
        db.update_source_regions(&record, Some(&after)).unwrap();
        let mut location = serde_json::json!({"path":path,"line":1});
        db.position_owner_line(ids[1], &mut location).unwrap();
        assert_eq!(
            location["line"], 1,
            "the caller location precedes its nested field interval"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn name_source_anchors_follow_retarget_relocation_aliases_and_trivia_without_cell_roots() -> Result<()> {
        use crate::semantic_plan::values::{Completed,StaticType,Value as OwnedValue};
        let root=std::env::temp_dir().join(format!("typeql-name-anchors-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();let first=root.join("first.lua");let second=root.join("second.lua");
        std::fs::write(&first,"ns.first=one\n").unwrap();std::fs::write(&second,"ns.alias=one\nns.first=two\n").unwrap();
        let db=Store::memory().unwrap();db.file(first.to_str().unwrap()).unwrap();db.file(second.to_str().unwrap()).unwrap();
        let cell=|name:&str| {let cell=db.cell_put(&CellFormula{operation:"namespace".into(),inputs:vec![],literals:serde_json::json!(name)}).unwrap();db.cell_complete(&cell,&Completed::new(OwnedValue::Namespace(name.into()),StaticType::Namespace).unwrap()).unwrap();cell};
        let one=cell("one");let two=cell("two");
        let first_key=CellNameKey{domain:None,namespace:"sample".into(),name:"first".into()};let alias_key=CellNameKey{domain:None,namespace:"sample".into(),name:"alias".into()};
        let named=|cell:CellId,path:&std::path::Path,line:u64|CellName{source:None,cell,metadata:serde_json::json!({"declared_by":"caller","definition":{"path":path,"line":line},"export_definition":{"path":path,"line":line},"doc":"alias","explicit_doc":"alias"})};
        db.cell_bind("sample","first",&named(one.clone(),&first,1)).unwrap();
        db.cell_bind("sample","alias",&named(one.clone(),&second,1)).unwrap();
        assert_eq!(db.source_export_names(first.to_str().unwrap()).unwrap(),vec![first_key.clone()]);
        assert_eq!(db.source_export_names(second.to_str().unwrap()).unwrap(),vec![alias_key.clone()]);
        db.cell_retarget_candidate(&first_key,"caller",&one,&two).unwrap();
        assert_eq!(db.source_export_names(first.to_str().unwrap()).unwrap(),vec![first_key.clone()]);
        db.cell_bind("sample","first",&named(two.clone(),&second,2)).unwrap();
        assert!(db.source_export_names(first.to_str().unwrap()).unwrap().is_empty());
        assert_eq!(db.source_export_names(second.to_str().unwrap()).unwrap(),vec![alias_key.clone(),first_key.clone()]);
        let old_links=read!(db,tx,{Ok(tx.open_multimap_table(REGION_FILES).unwrap().get(first.to_str().unwrap()).unwrap().count())}).unwrap();
        assert_eq!(old_links,0,"relocation removes the previous by_file entry");
        db.cell_remove_candidate(&first_key,"caller",&two).unwrap();db.cell_collect_garbage().unwrap();
        let remaining=read!(db,tx,{Ok(tx.open_table(REGIONS).unwrap().iter().unwrap().count())}).unwrap();
        assert_eq!(remaining,1,"candidate removal deletes its region and retains only the alias");
        assert!(db.cell_formula(&two).unwrap().is_none(),"source anchors must not retain immutable cells");
        assert_eq!(db.source_export_names(second.to_str().unwrap()).unwrap(),vec![alias_key]);
        db.commit().unwrap();db.start_command().unwrap();db.reset_request();
        std::fs::write(&second,"-- shifted\n\nns.alias=one\nns.first=two\n").unwrap();db.file(second.to_str().unwrap()).unwrap();
        let alias=db.cell_name("sample","alias").unwrap().unwrap();assert_eq!(alias.metadata["definition"]["line"],3);assert_eq!(alias.metadata["doc"],"alias");
        std::fs::remove_dir_all(root).unwrap();
        Ok(())
    }




}

impl Store {
    pub(super) fn position_owner_line(&self, owner: u64, location: &mut Value) -> Result<()> {
        let owner_key=region_key(&RegionOwner::Object(owner))?;
        read!(self, tx, {
            if let Some(region) = tx.open_table(REGIONS).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                .get(owner_key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))? {
                location["line"] = decode::<Region>(region.value())?.line.into();
            }
            Ok(())
        })
    }
}

impl Store {
    pub(super) fn syntax_state(&self, path: &str) -> Result<Value> {
        let Some(file) = self.source_record(path)? else {
            return Ok(serde_json::json!({}));
        };
        Ok(
            serde_json::json!({"source":file.source,"last_good_source":file.last_good,"runtime_source": if file.syntax.is_empty() || file.localized { file.last_good.as_ref().or(file.source.as_ref()) } else { None }, "errors":file.syntax,"localized":file.localized}),
        )
    }

}
impl Store {
    pub(super) fn syntax_failed(&self, id: u64) -> Result<bool> {
        let owner_key=region_key(&RegionOwner::Object(id))?;
        read!(self, tx, {
            let regions = tx.open_table(REGIONS).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
            let Some(row) = regions.get(owner_key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))? else { return Ok(false) };
            let region: Region = decode(row.value())?;
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(row) = files
                .get(region.file.as_str())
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
    fn a_broken_operator_is_localized_without_rewriting_other_payloads() {
        let path =
            std::env::temp_dir().join(format!("typeql-syntax-signal-{}.lua", std::process::id()));
        let before = "core.a=foo.value\ncore.b=1\n";
        std::fs::write(&path, before).unwrap();
        let db = Store::memory().unwrap();
        db.file(&path.to_string_lossy()).unwrap();
        let mut ids = Vec::new();
        for (line, name) in [(1, "a"), (2, "b")] {
            let id = db.allocate().unwrap();
            db.save(Role::Declaration,&id,&serde_json::json!({"project":900,"name":name,"definition":{"path":path,"line":line},"domain":"1","result":"1"})).unwrap();
            ids.push(id);
        }
        let descendant = db.allocate().unwrap();
        db.save(Role::Metric, &descendant, &"last good".to_owned())
            .unwrap();
        let before_descendant = db.record_bytes(Role::Metric, &descendant).unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        std::fs::write(&path, "core.a=foo.\ncore.b=1\n").unwrap();
        let mut file = db.source_record(&path.to_string_lossy()).unwrap().unwrap();
        let source = std::fs::read_to_string(&path).unwrap();
        let recovery = typeql_protocol::lua::recover(file.source.as_deref(), &source);
        file.syntax = recovery.errors;
        file.localized = recovery.localized;
        file.source = Some(source);
        db.write(|tx| {
            tx.open_table(FILES).unwrap().insert(file.path.as_str(), encode(&file)?.as_slice()).unwrap();
            Ok(())
        }).unwrap();
        assert!(db.syntax_failed(ids[0]).unwrap());
        assert!(!db.syntax_failed(ids[1]).unwrap());
        assert_eq!(db.record_bytes(Role::Metric, &descendant).unwrap(), before_descendant);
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
