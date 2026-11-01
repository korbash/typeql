//! Positions are presentation data. Keep one semantic source anchor and map
//! locations on reads/writes, without invalidating the semantic graph for trivia.
use super::*;
use serde_json::Value;
use typeql_protocol::lua::Tokens;
pub(super) struct PositionMap {
    from: String,
    to: String,
    a: Tokens,
    b: Tokens,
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
            let a = Tokens::parse(&from)?;
            let b = Tokens::parse(&to)?;
            (a.hash == b.hash).then(|| std::sync::Arc::new(PositionMap { from, to, a, b }))
        });
        self.position_cache.borrow_mut().insert(path, map.clone());
        Ok(map)
    }
    pub(super) fn canonical_offset(&self, path: &str, offset: u64) -> Result<u64> {
        let Some(map) = self.sources(path)? else {
            return Ok(offset);
        };
        Ok(map.b.map_byte(&map.a, offset as usize) as u64)
    }
    pub(super) fn position_definition(&self, value: &mut Value, original: bool) -> Result<()> {
        fn map_line(from: &str, to: &str, a: &Tokens, b: &Tokens, line: u64) -> u64 {
            let offset = from
                .split_inclusive('\n')
                .take(line.saturating_sub(1) as usize)
                .map(str::len)
                .sum::<usize>();
            to.as_bytes()[..a.map_byte(b, offset).min(to.len())]
                .iter()
                .filter(|&&c| c == b'\n')
                .count() as u64
                + 1
        }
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
                            let (from, to, a, b) = if original {
                                (&map.to, &map.from, &map.b, &map.a)
                            } else {
                                (&map.from, &map.to, &map.a, &map.b)
                            };
                            for key in ["line", "last", "first", "start_line", "end_line"] {
                                if let Some(line) = object.get(key).and_then(Value::as_u64) {
                                    object
                                        .insert(key.into(), map_line(from, to, a, b, line).into());
                                }
                            }
                            if object.get("kind").and_then(Value::as_str) == Some("LexicalScope") {
                                if let Some(byte) = object.get("offset").and_then(Value::as_u64) {
                                    object.insert(
                                        "offset".into(),
                                        (a.map_byte(&b, byte as usize) as u64).into(),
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
                                            (a.map_byte(&b, byte as usize) as u64).into(),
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
