//! Dirty means "check", not "execute". Input versions outlive invalidation.
use super::*;
use serde_json::Value;
pub(super) const CHECKS: TableDefinition<u64, &[u8]> = TableDefinition::new("objects.input_checks");
type Version = (u64, Option<[u8; 32]>);
fn semantic(value: &mut Value) {
    match value {
        Value::Object(object) => {
            // Literal payloads and captured Lua values may themselves contain
            // keys such as line or definition. They are semantic user data.
            if object.get("kind").and_then(Value::as_str) == Some("Literal") {
                return;
            }
            if object.get("kind").and_then(Value::as_str) == Some("Function") {
                for key in ["line", "last", "binding"] {
                    object.remove(key);
                }
            }
            if object.get("kind").and_then(Value::as_str) == Some("LexicalScope") {
                object.remove("offset");
            }
            if object.get("kind").and_then(Value::as_str) == Some("Namespace") {
                object.remove("definitions");
            }
            if object.get("kind").and_then(Value::as_str) == Some("Project") {
                // Internal query declarations are an index, not project members.
                // Public model and namespace references remain part of its value.
                object.remove("declarations");
            }
            if object
                .get("definition")
                .is_some_and(|v| v.is_null() || v["path"].is_string())
            {
                object.remove("definition");
            }
            for (key, value) in object.iter_mut() {
                if key != "literals" {
                    semantic(value);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                semantic(value)
            }
        }
        _ => {}
    }
}

impl Store {
    pub(super) fn saved_checks(&self, id: u64) -> Result<Option<Vec<Version>>> {
        read!(self, tx, {
            let table = match tx.open_table(CHECKS) {
                Ok(table) => table,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
                Err(error) => return Err(crate::CoreError::Storage(error.to_string())),
            };
            Ok(table
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| decode::<Vec<Version>>(row.value()))
                .transpose()?)
        })
    }
    pub(super) fn check_roots(&self, roots: &[u64]) -> Result<()> {
        let mut seen = HashSet::new();
        let mut todo = roots.to_vec();
        let mut affected = Vec::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) || !self.invalidated(id)? || self.check_current(id)? {
                continue;
            }
            affected.push(id);
            let inputs = self.saved_checks(id)?;
            // Ownership edges include a recipe's output. It is not an input
            // proof and must wait for the recipe instead of being checked first.
            if let Some(inputs) = inputs {
                todo.extend(inputs.into_iter().map(|(input, _)| input));
            } else {
                todo.extend(self.dependencies_of(id)?);
            }
        }
        self.refresh_descriptors(&affected)?;
        for &id in roots {
            self.check_current(id)?;
        }
        Ok(())
    }
    pub(super) fn check_dirty(&self) -> Result<()> {
        self.ensure_project()?;
        let start = std::time::Instant::now();
        let ids = read!(self, tx, {
            let index = tx
                .open_table(READINESS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut ids = Vec::new();
            for row in index
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (id, flag) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if flag.value() != 0 {
                    ids.push(id.value());
                }
            }
            Ok(ids)
        })?;
        for &id in &ids {
            self.check_current(id)?;
        }
        let checked = start.elapsed();
        self.refresh_descriptors(&ids)?;
        if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            eprintln!(
                "typeql-dirty: {} rows, proofs {:?}, descriptors {:?}",
                ids.len(),
                checked,
                start.elapsed() - checked
            );
        }
        Ok(())
    }
    pub(super) fn reference_only(&self, id: u64) -> Result<bool> {
        read!(self, tx, {
            Ok(tx
                .open_table(REFERENCES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|r| r.value() == 1))
        })
    }
    /// A cell's source definition is immutable. Its native plan also carries
    /// the current member/realization directory, read by row and query plans.
    pub(crate) fn mark_definition_plan(&self, id: u64) -> Result<()> {
        if self.definition_plan(id)? {
            return Ok(());
        }
        self.write(|tx| {
            tx.open_table(REFERENCES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, 2)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.changed.set(true);
            Ok(())
        })
    }
    pub(super) fn definition_plan(&self, id: u64) -> Result<bool> {
        read!(self, tx, {
            Ok(tx
                .open_table(REFERENCES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|v| v.value() == 2))
        })
    }
    pub(super) fn result_hash_for_id<T: Serialize>(
        &self,
        role: Role,
        id: u64,
        body: &T,
        key: Option<&Vec<u8>>,
    ) -> Result<[u8; 32]> {
        if role == Role::Definition {
            let mut value =
                serde_json::to_value(body).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let reference_only = self.reference_only(id)?;
            if !reference_only && !value["cell"].is_string() {
                return self.result_hash(role, body, key);
            }
            if reference_only && value["kind"] == "Application" {
                // Construction inputs are proofs. Parents consume the stable
                // returned SDK handle, not the recipe's changing input list.
                value = serde_json::json!({"kind":"Application","result":value["result"]});
            }
            if value["cell"].is_string() && value["kind"] == "Dimension" && value["owner"].is_null()
            {
                // Type-only copies describe the immutable definition cell.
                // Filling a lazy Lua metadata view is not a new type result.
                value.as_object_mut().unwrap().remove("metadata");
            }
            // Cell inputs and type hashes are already immutable results.
            // Native projection rows may still be pending publication; folding
            // their provisional versions would change this hash at a read barrier.
            semantic(&mut value);
            return Ok(Sha256::digest(encode(&(role, value))?).into());
        }
        self.result_hash(role, body, key)
    }
    pub(super) fn semantic_version(&self, id: u64) -> Result<Option<[u8; 32]>> {
        if let Some(version) = self.result_versions.borrow().get(&id) {
            return Ok(Some(*version));
        }
        if let Some(version) = self.semantic_versions.borrow().get(&id) {
            return Ok(*version);
        }
        let version = read!(self, tx, {
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if let Some(hash) = objects
                .inspect(id, |bytes| {
                    record_field::<Option<[u8; 32]>>(bytes, "semantic_hash")
                        .map(|field| field.and_then(|(value, _, _)| value))
                        .map_err(|e| redb::StorageError::Corrupted(e.to_string()))
                })
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                return Ok(hash);
            }
            if let Some(row) = tx
                .open_table(names::VERSIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                return Ok(Some(row.value().try_into().map_err(|_| {
                    crate::CoreError::Storage("invalid name input version".into())
                })?));
            }
            let regions = tx
                .open_table(source::REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if let Some(row) = regions
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                return Ok(decode::<source::Region>(row.value())?.hash);
            }
            let files = tx
                .open_table(FILE_INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let result = files
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| decode::<FileInput>(row.value()))
                .transpose()?
                .and_then(|f| f.semantic_hash)
                .map(|s| Sha256::digest(s.as_bytes()).into());
            Ok(result)
        })?;
        self.semantic_versions.borrow_mut().insert(id, version);
        Ok(version)
    }
    pub(super) fn type_hashes(
        &self,
        staged: &std::collections::BTreeMap<u64, Value>,
    ) -> Result<std::collections::BTreeMap<u64, [u8; 32]>> {
        // Hash the finite reachable type graph, including back references.
        // A recursion marker containing a model revision made primitive/self
        // cycles change identity after unrelated edits. Flat canonical graphs
        // are independent of traversal order and the current flush batch.
        let mut bodies = staged
            .iter()
            .map(|(&id, body)| (id, Some(body.clone())))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut normalized = std::collections::BTreeMap::<u64, (Value, Vec<u64>)>::new();
        let mut hashes = std::collections::BTreeMap::new();
        for &root in staged.keys() {
            let mut records = std::collections::BTreeMap::new();
            let mut todo = vec![root];
            while let Some(id) = todo.pop() {
                if records.contains_key(&id) {
                    continue;
                }
                if !normalized.contains_key(&id) {
                    if !bodies.contains_key(&id) {
                        let body = read!(self, tx, {
                            let table = tx
                                .open_table(OBJECTS)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                            Ok(table
                                .get(id)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                .map(|v| decode::<Record<Value>>(v.value()))
                                .transpose()?
                                .filter(|v| v.role == Role::Set)
                                .map(|v| v.body))
                        })?;
                        bodies.insert(id, body);
                    }
                    let mut dependencies = std::collections::BTreeSet::new();
                    let body = if let Some(body) = bodies[&id].clone() {
                        let node: crate::sets::Node<codec::TypeRef> = serde_json::from_value(body)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        let node = node.map_types(|reference| {
                            let target = match &reference {
                                codec::TypeRef::Id(id) => Some(*id),
                                codec::TypeRef::Primitive(key) if !key.is_empty() => {
                                    self.type_object_id(key)?
                                }
                                _ => None,
                            };
                            Ok(if let Some(target) = target {
                                dependencies.insert(target);
                                codec::TypeRef::Id(target)
                            } else {
                                reference
                            })
                        })?;
                        serde_json::to_value(node)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    } else {
                        serde_json::json!({"missing":id})
                    };
                    normalized.insert(id, (body, dependencies.into_iter().collect()));
                }
                let (body, dependencies) = &normalized[&id];
                records.insert(id, body.clone());
                todo.extend(dependencies);
            }
            let mut hash = Sha256::new();
            hash.update(b"typeql-type-graph-v2");
            hash.update(encode(&records)?);
            hashes.insert(root, hash.finalize().into());
        }
        Ok(hashes)
    }
    pub(super) fn result_hash<T: Serialize>(
        &self,
        role: Role,
        body: &T,
        key: Option<&Vec<u8>>,
    ) -> Result<[u8; 32]> {
        let mut hash = Sha256::new();
        hash.update([role as u8]);
        if role != Role::Definition {
            if let Some(key) = key {
                hash.update(key);
            }
            if role == Role::Metric {
                let mut value = serde_json::to_value(body)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                // Locations describe a formula's spelling, not its result.
                // Native adapters may attach them after declaration publication.
                if let Some(annotations) =
                    value.get_mut("annotations").and_then(Value::as_object_mut)
                {
                    for key in [
                        "definition",
                        "source_definition",
                        "materialization_definition",
                    ] {
                        annotations.remove(key);
                    }
                }
                hash.update(encode(&value)?);
                return Ok(hash.finalize().into());
            }
            if role == Role::Plan {
                let mut value = serde_json::to_value(body)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if value["tag"] == "model" {
                    // Realization binds an already declared schema to SQL.
                    // It changes the graph revision, not the forward type.
                    if let Some(fields) = value.as_object_mut() {
                        fields.remove("reverse");
                    }
                }
                hash.update(encode(&value)?);
            } else {
                hash.update(encode(body)?);
            }
            return Ok(hash.finalize().into());
        }
        let mut value =
            serde_json::to_value(body).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        match value["kind"].as_str() {
            Some("Application") => {
                if let Some(result) = value["result"].as_u64() {
                    hash.update(result.to_le_bytes());
                    hash.update(encode(&self.semantic_version(result)?)?);
                    return Ok(hash.finalize().into());
                }
            }
            Some("Module" | "Registry") => {
                if let Some(id) = value["value"].as_u64() {
                    if value["kind"] == "Module" {
                        let callable = self
                            .record_bytes(Role::Definition, &id)?
                            .map(|(_, bytes)| decode::<Record<Value>>(&bytes))
                            .transpose()?
                            .is_some_and(|row| row.body["kind"] == "Function");
                        if callable {
                            // Importers retain a callable handle. Calling it
                            // observes its implementation separately.
                            hash.update(id.to_le_bytes());
                            return Ok(hash.finalize().into());
                        }
                    }
                    hash.update(encode(&self.semantic_version(id)?)?);
                }
                // Internal lexical observations serve navigation inside this
                // module. Importers consume its exported value, whose hash
                // already folds public declarations and captured callables.
                // A changed unused local must not propagate through imports.
                if value["conservative"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())
                {
                    hash.update(
                        self.project
                            .borrow()
                            .as_ref()
                            .unwrap()
                            .storage_revision
                            .to_le_bytes(),
                    );
                }
                return Ok(hash.finalize().into());
            }
            Some("Dimension") => {
                if let Some(key) = value["key"].as_str() {
                    if let Some(id) = self.type_object_id(key)? {
                        hash.update(encode(&self.semantic_version(id)?)?);
                    }
                }
                for id in value["owner"]["catalog"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                {
                    let body = read!(self, tx, {
                        let table = tx
                            .open_table(OBJECTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        Ok(table
                            .get(id)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .map(|v| decode::<Record<Value>>(v.value()))
                            .transpose()?
                            .map(|v| v.body))
                    })?;
                    if body.as_ref().is_some_and(|v| v["kind"] == "Expression") {
                        hash.update(encode(&self.semantic_version(id)?)?);
                    }
                }
            }
            Some("Metric") => {
                if let Some(id) = value["native_id"].as_u64() {
                    hash.update(encode(&self.semantic_version(id)?)?);
                }
            }
            Some("Expression") => {
                if let Some(id) = value["syntax"]["value"].as_u64() {
                    hash.update(encode(&self.semantic_version(id)?)?);
                }
                if let Some(id) = value["syntax"]["dtype"].as_u64() {
                    let body = read!(self, tx, {
                        let table = tx
                            .open_table(OBJECTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        Ok(table
                            .get(id)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .map(|v| decode::<Record<Value>>(v.value()))
                            .transpose()?
                            .map(|v| v.body))
                    })?;
                    if let Some(key) = body.as_ref().and_then(|v| v["key"].as_str()) {
                        if let Some(id) = self.type_object_id(key)? {
                            hash.update(encode(&self.semantic_version(id)?)?);
                        }
                    }
                }
            }
            Some("Group" | "Namespace") => {
                if let Some(members) = value["members"].as_object_mut() {
                    for value in members.values_mut() {
                        if let Some(id) = value.as_u64() {
                            *value = serde_json::to_value(self.semantic_version(id)?).unwrap();
                        }
                    }
                }
            }
            // A lexical scope returns bindings to handles. Their currentness
            // stays in input proofs; callable captures and maps retain values.
            Some("LexicalMap") => {
                fn refs(db: &Store, v: &mut Value) -> Result<()> {
                    match v {
                        Value::Object(object) => {
                            if matches!(
                                object.get("kind").and_then(Value::as_str),
                                Some("Object" | "Map")
                            ) {
                                if let Some(id) = object.get("value").and_then(Value::as_u64) {
                                    object.insert(
                                        "value".into(),
                                        serde_json::to_value(db.semantic_version(id)?).unwrap(),
                                    );
                                }
                                return Ok(());
                            }
                            if object.get("kind").and_then(Value::as_str) == Some("Literal") {
                                return Ok(());
                            }
                            for v in object.values_mut() {
                                refs(db, v)?;
                            }
                        }
                        Value::Array(values) => {
                            for v in values {
                                refs(db, v)?;
                            }
                        }
                        _ => {}
                    }
                    Ok(())
                }
                refs(self, &mut value)?;
            }
            Some("Function") => {
                hash.update(codec_hash());
                hash.update(&self.project.borrow().as_ref().unwrap().sdk_semantics_hash);
                if value["opaque"] == true {
                    hash.update(
                        self.project
                            .borrow()
                            .as_ref()
                            .unwrap()
                            .storage_revision
                            .to_le_bytes(),
                    );
                }
                if let Some(path) = value["path"].as_str() {
                    let file = self.source_record(path)?;
                    if let Some(file) = file {
                        if let Some(source) = file.locations_source.or(file.source) {
                            let code = value["binding"]["start"]
                                .as_u64()
                                .zip(value["binding"]["end"].as_u64())
                                .and_then(|(a, b)| source.get(a as usize..b as usize))
                                .unwrap_or(&source);
                            let code = if typeql_protocol::lua::Tokens::parse(code).is_some() {
                                typeql_protocol::lua::fingerprint(code)
                            } else {
                                typeql_protocol::lua::fingerprint(&format!("return function{code}"))
                            };
                            hash.update(code);
                        }
                    }
                }
                for id in value["captures"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                {
                    hash.update(encode(&self.semantic_version(id)?)?);
                }
            }
            _ => {}
        }
        semantic(&mut value);
        hash.update(encode(&value)?);
        Ok(hash.finalize().into())
    }
    /// Resolve a complete facade publication together. Recursive SDK objects
    /// can refer to records which did not exist when their first row was saved.
    /// Hash dependency components once, instead of retaining those provisional
    /// versions or repeatedly hashing cycles to an impossible fixed point.
    pub(super) fn seal_definitions(&self, ids: &[u64]) -> Result<()> {
        use std::collections::{BTreeMap, HashMap};
        let records = read!(self, tx, {
            let table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut records = BTreeMap::new();
            let publication = ids.iter().copied().collect::<HashSet<_>>();
            let mut visited = HashSet::new();
            let mut todo = ids.to_vec();
            while let Some(id) = todo.pop() {
                if !visited.insert(id) {
                    continue;
                }
                let row = table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let Some(row) = row else {
                    if publication.contains(&id) {
                        return Err(format!("missing published definition {id}").into());
                    }
                    continue;
                };
                #[derive(Deserialize)]
                struct Header {
                    role: Role,
                }
                let header: Header = decode(row.value())?;
                if header.role != Role::Definition {
                    if publication.contains(&id) {
                        return Err("invalid definition publication".into());
                    }
                    continue;
                }
                // A partial publication can enter an existing cycle. Include
                // its ready neighbours, without reviving unexecuted dirty work.
                if !publication.contains(&id) && tx.readiness(id)? != Some(State::Current) {
                    continue;
                }
                let row: Record<Value> = decode(row.value())?;
                // Translated declarations already have immutable cell results.
                // Legacy facade publication must not rehash their projections.
                if row.body["cell"].is_string() || row.body["kind"] == "Project" {
                    continue;
                }
                todo.extend(self.dependencies_of(id)?);
                records.insert(id, row);
            }
            Ok(records)
        })?;
        let mut graph = BTreeMap::new();
        let mut reverse: BTreeMap<u64, Vec<u64>> =
            records.keys().map(|&id| (id, Vec::new())).collect();
        for &id in records.keys() {
            // Ownership and observation edges belong to CHECKS. Only references
            // folded by result_hash form semantic output cycles.
            let body = &records[&id].body;
            let values = |value: &Value| {
                value
                    .as_object()
                    .into_iter()
                    .flat_map(|v| v.values())
                    .filter_map(Value::as_u64)
                    .collect::<Vec<_>>()
            };
            let dependencies = if self.reference_only(id)? {
                Vec::new()
            } else {
                match body["kind"].as_str() {
                    Some("Group" | "Namespace") => values(&body["members"]),
                    Some("Module" | "Registry") => body["value"].as_u64().into_iter().collect(),
                    Some("Function") => body["captures"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                        .collect(),
                    Some("Dimension") => body["owner"]["catalog"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                        .filter(|id| {
                            records
                                .get(id)
                                .is_some_and(|row| row.body["kind"] == "Expression")
                        })
                        .collect(),
                    Some("LexicalScope" | "LexicalMap") => self.dependencies_of(id)?,
                    _ => Vec::new(),
                }
            };
            let dependencies = dependencies
                .into_iter()
                .filter(|input| records.contains_key(input))
                .collect::<Vec<_>>();
            for input in &dependencies {
                reverse.get_mut(input).unwrap().push(id);
            }
            graph.insert(id, dependencies);
        }
        // Iterative Kosaraju traversal also handles long chains without using
        // the Rust stack. Edges point from a consumer to its inputs.
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        for &id in records.keys() {
            let mut todo = vec![(id, false)];
            while let Some((id, expanded)) = todo.pop() {
                if expanded {
                    order.push(id);
                    continue;
                }
                if !seen.insert(id) {
                    continue;
                }
                todo.push((id, true));
                todo.extend(graph[&id].iter().rev().map(|&input| (input, false)));
            }
        }
        seen.clear();
        let mut components = Vec::new();
        for &id in order.iter().rev() {
            let mut component = Vec::new();
            let mut todo = vec![id];
            while let Some(id) = todo.pop() {
                if !seen.insert(id) {
                    continue;
                }
                component.push(id);
                todo.extend(reverse[&id].iter().copied());
            }
            if !component.is_empty() {
                component.sort_unstable();
                components.push(component);
            }
        }
        struct Versions<'a>(&'a RefCell<HashMap<u64, [u8; 32]>>);
        impl Drop for Versions<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().clear();
            }
        }
        let guard = Versions(&self.result_versions);
        for component in components.into_iter().rev() {
            let cyclic = component.len() > 1 || graph[&component[0]].contains(&component[0]);
            if cyclic {
                for &id in &component {
                    let mut hash = Sha256::new();
                    hash.update(b"sdk-component-link");
                    hash.update(id.to_le_bytes());
                    self.result_versions
                        .borrow_mut()
                        .insert(id, hash.finalize().into());
                }
            }
            let mut hashes = Vec::new();
            for &id in &component {
                let row = &records[&id];
                hashes.push((
                    id,
                    self.result_hash_for_id(
                        Role::Definition,
                        id,
                        &row.body,
                        row.semantic_key.as_ref(),
                    )?,
                ));
            }
            if cyclic {
                let component: [u8; 32] = Sha256::digest(encode(&hashes)?).into();
                for (id, _) in &mut hashes {
                    let mut hash = Sha256::new();
                    hash.update(b"sdk-component-result");
                    hash.update(component);
                    hash.update(id.to_le_bytes());
                    self.result_versions
                        .borrow_mut()
                        .insert(*id, hash.finalize().into());
                }
            } else {
                self.result_versions.borrow_mut().extend(hashes);
            }
        }
        let versions = self.result_versions.take();
        drop(guard);
        let mut updates = Vec::new();
        let mut changed = Vec::new();
        let mut revived = Vec::new();
        let publication = records.keys().copied().collect::<Vec<_>>();
        for (id, mut row) in records {
            let version = Some(versions[&id]);
            if row.semantic_hash != version {
                changed.push(id);
            }
            if self.invalidated(id)? {
                revived.push(id);
            }
            if row.semantic_hash != version {
                row.semantic_hash = version;
                updates.push((id, encode(&row)?));
            }
        }
        let produced = publication.iter().copied().collect::<HashSet<_>>();
        if !changed.is_empty() {
            self.invalidate_except(&changed, &produced, true)?;
        }
        if !revived.is_empty() {
            self.write(|tx| {
                for id in revived {
                    tx.set_readiness(id, State::Current)?;
                }
                Ok(())
            })?;
            self.changed.set(true);
        }
        if !updates.is_empty() {
            self.write(|tx| {
                let mut table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for (id, bytes) in &updates {
                    tx.set_readiness(*id, State::Current)?;
                    table
                        .insert(*id, bytes.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    self.row_writes.set(self.row_writes.get() + 1);
                    self.row_write_bytes
                        .set(self.row_write_bytes.get() + bytes.len() as u64);
                }
                self.changed.set(true);
                Ok(())
            })?;
        }
        if !changed.is_empty() {
            self.project
                .borrow_mut()
                .as_mut()
                .unwrap()
                .semantic_revision += 1;
        }
        self.check_cache.borrow_mut().clear();
        self.seal_output_checks(&publication)
    }
    pub(super) fn seal_checks(&self, id: u64, inputs: &[u64]) -> Result<()> {
        let versions: Vec<Version> = inputs
            .iter()
            .filter(|&&input| input != id)
            .map(|&input| Ok((input, self.semantic_version(input)?)))
            .collect::<Result<_>>()?;
        let encoded = encode(&versions)?;
        let same = read!(self, tx, {
            let table = match tx.open_table(CHECKS) {
                Ok(t) => t,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(false),
                Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
            };
            Ok(table
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|v| v.value() == encoded.as_slice()))
        })?;
        if same {
            return Ok(());
        }
        let current = read!(self, tx, { Ok(tx.readiness(id)? == Some(State::Current)) })?;
        let proofs = current.then(|| self.check_cache.take());
        let result = self.write(|tx| {
            tx.open_table(CHECKS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, encoded.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        });
        if result.is_ok() && current {
            // The current flag already certifies this published output. A
            // final input reseal changes neither it nor its consumers' values.
            *self.check_cache.borrow_mut() = proofs.unwrap();
            self.check_cache.borrow_mut().insert(id, true);
        }
        result
    }
    pub(crate) fn check_current(&self, root: u64) -> Result<bool> {
        if self.syntax_failed(root)? {
            if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                eprintln!("typeql-proof: object {root}, syntax error");
            }
            return Ok(false);
        }
        if let Some(value) = self.check_cache.borrow().get(&root) {
            return Ok(*value);
        }
        // Check a reachable component once, then propagate failed proofs back
        // through its dependency edges. An early return caches only the root
        // and repeats the same large SCC for every other dirty record.
        let mut seen = HashSet::new();
        let mut todo = vec![root];
        let mut reverse = std::collections::HashMap::<u64, Vec<u64>>::new();
        let mut invalid = HashSet::new();
        let mut stale = Vec::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(current) = self.check_cache.borrow().get(&id).copied() {
                if !current {
                    invalid.insert(id);
                }
                continue;
            }
            // A current flag is already the publication's proof. Do not copy
            // a ready project's large catalogue merely to read its header.
            if read!(self, tx, { tx.readiness(id) })? == Some(State::Current) {
                continue;
            }
            #[derive(Deserialize)]
            struct Header {
                deleted: bool,
                role: Role,
            }
            let row = read!(self, tx, {
                let table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| v.value().to_vec()))
            })?;
            let Some(bytes) = row else {
                let file = read!(self, tx, {
                    let table = tx
                        .open_table(FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(table
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_some())
                })?;
                let region = read!(self, tx, {
                    Ok(tx
                        .open_table(source::REGIONS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_some())
                })?;
                let name = read!(self, tx, {
                    Ok(tx
                        .open_table(names::VERSIONS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_some())
                })?;
                if !file && !region && !name {
                    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                        eprintln!("typeql-proof: missing input {id}");
                    }
                    invalid.insert(id);
                }
                continue;
            };
            let header: Header = decode(&bytes)?;
            if header.deleted {
                if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                    eprintln!("typeql-proof: deleted object {id}");
                }
                invalid.insert(id);
                continue;
            }
            if !self.invalidated(id)? {
                continue;
            }
            self.note_pending_scope(id, &bytes)?;
            if header.role == Role::Definition {
                let row: Record<Value> = decode(&bytes)?;
                if row.body["kind"] == "Module"
                    && row.body["conservative"]
                        .as_array()
                        .is_some_and(|v| !v.is_empty())
                {
                    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                        eprintln!(
                            "typeql-proof: conservative module {id}: {}",
                            row.body["conservative"]
                        );
                    }
                    invalid.insert(id);
                    continue;
                }
            }
            let versions = self.saved_checks(id)?;
            let Some(versions) = versions else {
                if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                    eprintln!("typeql-proof: object {id} has no saved input proof");
                }
                invalid.insert(id);
                continue;
            };
            stale.push((id, bytes));
            for (input, expected) in versions {
                let actual = self.semantic_version(input)?;
                if actual != expected {
                    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                        let body = self
                            .record_bytes(Role::Definition, &input)?
                            .and_then(|(_, bytes)| decode::<Record<Value>>(&bytes).ok())
                            .map(|row| row.body);
                        eprintln!("typeql-proof: object {id}, changed input {input}; expected={expected:?}, actual={actual:?}, body={}",serde_json::json!(body));
                    }
                    invalid.insert(id);
                } else {
                    reverse.entry(input).or_default().push(id);
                    todo.push(input);
                }
            }
        }
        let mut failures = invalid.iter().copied().collect::<Vec<_>>();
        while let Some(input) = failures.pop() {
            for &parent in reverse.get(&input).into_iter().flatten() {
                if invalid.insert(parent) {
                    failures.push(parent);
                }
            }
        }
        stale.retain(|(id, _)| !invalid.contains(id));
        if !stale.is_empty() && !self.read_only {
            // Publishing flags changes no semantic versions or proof verdicts.
            let proofs = self.check_cache.take();
            let versions = self.semantic_versions.take();
            let published = self.write(|tx| {
                for (id, _) in &stale {
                    tx.set_readiness(*id, State::Current)?;
                }
                Ok(())
            });
            *self.check_cache.borrow_mut() = proofs;
            *self.semantic_versions.borrow_mut() = versions;
            published?;
            self.checked.set(self.checked.get() + stale.len() as u64);
            self.models_checked.set(
                self.models_checked.get()
                    + stale
                        .iter()
                        .filter(|(_, bytes)| {
                            record_field::<Role>(bytes, "role")
                                .ok()
                                .flatten()
                                .is_some_and(|v| v.0 == Role::Declaration)
                        })
                        .count() as u64,
            );
            self.changed.set(true);
        }
        self.check_cache
            .borrow_mut()
            .extend(seen.into_iter().map(|id| (id, !invalid.contains(&id))));
        Ok(!invalid.contains(&root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn realization_preserves_forward_type_but_variants_change_it() {
        let db = Store::memory().unwrap();
        let id = db.allocate().unwrap();
        let mut plan: crate::catalog::Plan =
            serde_json::from_value(serde_json::json!({"id":id,"tag":"model"})).unwrap();
        db.save(Role::Plan, &id, &plan).unwrap();
        let before = db.semantic_version(id).unwrap();
        let revision = db.semantic_revision();
        plan.reverse = Some(999);
        db.save(Role::Plan, &id, &plan).unwrap();
        assert_eq!(db.semantic_version(id).unwrap(), before);
        assert!(db.semantic_revision() > revision);
        plan.variants.push(std::collections::BTreeMap::from([(
            "flag".into(),
            "1".into(),
        )]));
        db.save(Role::Plan, &id, &plan).unwrap();
        assert_ne!(db.semantic_version(id).unwrap(), before);
    }

    #[test]
    fn absent_proofs_after_a_reset_keep_descriptors_dirty() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let db = saved;
        db.start_command().unwrap();
        let id = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &id,
            &super::super::facade::Definition::Group {
                members: Default::default(),
            },
        )
        .unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        db.write(|tx| {
            tx.delete_table(CHECKS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })
        .unwrap();
        db.invalidate(&[id]).unwrap();
        db.check_roots(&[id]).unwrap();
        assert!(db.invalidated(id).unwrap());
    }
    #[test]
    fn scoped_proofs_revalidate_roots_without_visiting_other_dirty_outputs() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let db = saved;
        db.start_command().unwrap();
        let input = db.allocate().unwrap();
        let output = db.allocate().unwrap();
        let independent = db.allocate().unwrap();
        for id in [input, output, independent] {
            db.save(Role::Metric, &id, &format!("metric {id}")).unwrap();
        }
        db.replace_dependencies(output, [input]).unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        db.invalidate(&[input, independent]).unwrap();
        db.check_roots(&[output]).unwrap();
        assert!(!db.invalidated(input).unwrap());
        assert!(!db.invalidated(output).unwrap());
        assert!(db.invalidated(independent).unwrap());
        db.save(Role::Metric, &input, &"changed".to_owned())
            .unwrap();
        db.check_roots(&[output]).unwrap();
        assert!(db.invalidated(output).unwrap());
        assert!(db.invalidated(independent).unwrap());
    }
    #[test]
    fn refreshed_reference_descriptors_allow_a_later_pass_to_prove_native_consumers() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let db = saved;
        db.start_command().unwrap();
        let input = db.allocate().unwrap();
        let group = db.allocate().unwrap();
        let consumer = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &input,
            &serde_json::json!({"kind":"Literal","value":1}),
        )
        .unwrap();
        db.write(|tx| {
            tx.open_table(REFERENCES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(group, 1)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })
        .unwrap();
        db.save(
            Role::Definition,
            &group,
            &super::super::facade::Definition::Group {
                members: [("value".into(), input)].into(),
            },
        )
        .unwrap();
        db.extend_dependencies(group, &[input]).unwrap();
        db.save(Role::Metric, &consumer, &"consumer".to_owned())
            .unwrap();
        db.replace_dependencies(consumer, [group]).unwrap();
        db.commit().unwrap();
        db.start_command().unwrap();
        db.reset_request();
        db.save(
            Role::Definition,
            &input,
            &serde_json::json!({"kind":"Literal","value":2}),
        )
        .unwrap();
        db.check_dirty().unwrap();
        db.check_dirty().unwrap();
        assert!(!db.invalidated(consumer).unwrap());
    }
    #[test]
    fn observed_data_is_not_a_member_reference_of_its_container() {
        for kind in ["FileBytes", "Environment"] {
            let db = Store::memory().unwrap();
            let input = db.allocate().unwrap();
            let container = db.allocate().unwrap();
            let body =
                |hash| serde_json::json!({"kind":kind,"path":"data.txt","name":"DATA","hash":hash});
            db.save(Role::Definition, &input, &body("before")).unwrap();
            db.evaluate(&serde_json::json!({"method":"definition_put","id":container,"reference_only":true,"definition":{"kind":"Group","members":{}}})).unwrap();
            db.extend_dependencies(container, &[input]).unwrap();
            db.commit().unwrap();
            db.reset_request();
            db.start_command().unwrap();
            db.save(Role::Definition, &input, &body("after")).unwrap();
            db.check_dirty().unwrap();
            assert!(db.invalidated(container).unwrap(), "{kind}");
        }
    }
    #[test]
    fn a_changed_input_invalidates_proofs_retained_across_no_op_registration() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let db = saved;
        db.start_command().unwrap();
        let input = db.allocate().unwrap();
        let output = db.allocate().unwrap();
        db.save(Role::Metric, &input, &"before".to_owned()).unwrap();
        db.save(Role::Metric, &output, &"output".to_owned())
            .unwrap();
        db.replace_dependencies(output, [input]).unwrap();
        db.check_dirty().unwrap();
        assert!(db.check_current(output).unwrap());
        db.bind(Role::Metric, &output, output).unwrap();
        assert!(db.check_current(output).unwrap());
        db.save(Role::Metric, &input, &"after".to_owned()).unwrap();
        assert!(!db.check_current(output).unwrap());
        assert!(db.invalidated(output).unwrap());
    }
    #[test]
    fn construction_result_identity_cuts_off_changed_input_proofs() {
        let db = Store::memory().unwrap();
        let id = db.allocate().unwrap();
        db.write(|tx| {
            tx.open_table(REFERENCES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, 1)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })
        .unwrap();
        let mut body = serde_json::json!({"kind":"Application","function_id":900,"arguments":[],"inputs":[901],"result":902});
        db.save(Role::Definition, &id, &body).unwrap();
        let before = db.semantic_version(id).unwrap();
        body["inputs"] = serde_json::json!([903, 904]);
        db.save(Role::Definition, &id, &body).unwrap();
        assert_eq!(before, db.semantic_version(id).unwrap());
        body["result"] = serde_json::json!(905);
        db.save(Role::Definition, &id, &body).unwrap();
        assert_ne!(before, db.semantic_version(id).unwrap());
    }
    #[test]
    fn first_plan_publication_seals_forward_sources_but_later_changes_invalidate_them() {
        let db = Store::memory().unwrap();
        let plan_id = db.allocate().unwrap();
        db.reserve(Role::Plan, &plan_id).unwrap();
        let source_id = db.allocate().unwrap();
        let source = crate::sources::Record {
            data: serde_json::from_value(serde_json::json!({"tag":"model","id":plan_id})).unwrap(),
            input: None,
            alternatives: Vec::new(),
            branches: Vec::new(),
        };
        db.save(Role::Source, &source_id, &source).unwrap();
        let mut plan: crate::catalog::Plan =
            serde_json::from_value(serde_json::json!({"id":plan_id,"tag":"model","name":"first"}))
                .unwrap();
        db.begin_native_publication();
        db.save(Role::Plan, &plan_id, &plan).unwrap();
        db.finish_native_publication(true).unwrap();
        assert!(db
            .load::<_, crate::sources::Record>(Role::Source, &source_id)
            .unwrap()
            .is_some());
        db.commit().unwrap();
        db.begin().unwrap();
        assert!(db.check_current(source_id).unwrap());
        plan.name = "changed".into();
        db.save(Role::Plan, &plan_id, &plan).unwrap();
        assert!(db
            .load::<_, crate::sources::Record>(Role::Source, &source_id)
            .unwrap()
            .is_none());
    }
    #[test]
    fn lexical_binding_hashes_do_not_fold_targets_but_callable_captures_do() {
        use super::super::facade::Definition;
        let db = Store::memory().unwrap();
        let input = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &input,
            &Definition::Literal {
                value: serde_json::json!(1),
            },
        )
        .unwrap();
        let capture = serde_json::json!({"method":"lexical_put","path":"/capture.lua","offset":0,"ordinal":1,"return_id":true,
            "bindings":{"input":{"value":{"kind":"Object","value":input},"local":true}}});
        let scope = db.evaluate(&capture).unwrap().as_u64().unwrap();
        let scope_hash = db.semantic_version(scope).unwrap();
        let function = serde_json::json!({"kind":"Function","captures":[input]});
        let map = serde_json::json!({"kind":"LexicalMap","members":{"input":{"kind":"Object","value":input}}});
        let hashes = |body: &Value| db.result_hash(Role::Definition, body, None).unwrap();
        let function_hash = hashes(&function);
        let map_hash = hashes(&map);
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.save(
            Role::Definition,
            &input,
            &Definition::Literal {
                value: serde_json::json!(2),
            },
        )
        .unwrap();
        assert!(db.evaluate(&serde_json::json!({"method":"lexical_get","path":"/capture.lua","offset":0,"ordinal":1})).unwrap().is_null());
        let writes = db.row_writes.get();
        db.evaluate(&capture).unwrap();
        assert_eq!(
            db.row_writes.get(),
            writes,
            "replayed bindings must not rewrite a scope when only its target changed"
        );
        assert_eq!(db.semantic_version(scope).unwrap(), scope_hash);
        assert_ne!(hashes(&function), function_hash);
        assert_ne!(hashes(&map), map_hash);
    }
    #[test]
    fn ownership_cycles_do_not_change_leaf_output_hashes() {
        use super::super::facade::Definition;
        let db = Store::memory().unwrap();
        let a = db.allocate().unwrap();
        let b = db.allocate().unwrap();
        let group = Definition::Group {
            members: [("s:child".into(), b)].into(),
        };
        let alias = Definition::Presentation {
            target: a,
            path: "alias".into(),
            name: "alias".into(),
        };
        db.save(Role::Definition, &a, &group).unwrap();
        db.save(Role::Definition, &b, &alias).unwrap();
        db.seal_definitions(&[a, b]).unwrap();
        assert_eq!(
            db.semantic_version(b).unwrap(),
            Some(db.result_hash(Role::Definition, &alias, None).unwrap())
        );
        assert_eq!(
            db.semantic_version(a).unwrap(),
            Some(db.result_hash(Role::Definition, &group, None).unwrap())
        );
    }
    #[test]
    fn recursive_definition_hashes_are_stable_across_partial_publications() {
        use super::super::facade::Definition;
        let db = Store::memory().unwrap();
        let a = db.allocate().unwrap();
        let b = db.allocate().unwrap();
        let literal = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &literal,
            &Definition::Literal {
                value: serde_json::json!(1),
            },
        )
        .unwrap();
        let left = Definition::Group {
            members: [("s:next".into(), b)].into(),
        };
        let right = Definition::Group {
            members: [("s:next".into(), a), ("s:value".into(), literal)].into(),
        };
        db.save(Role::Definition, &a, &left).unwrap();
        db.save(Role::Definition, &b, &right).unwrap();
        db.seal_definitions(&[a, b, literal]).unwrap();
        let before = db.semantic_version(a).unwrap();
        db.seal_definitions(&[a]).unwrap();
        assert_eq!(db.semantic_version(a).unwrap(), before);
        db.save(
            Role::Definition,
            &literal,
            &Definition::Literal {
                value: serde_json::json!(2),
            },
        )
        .unwrap();
        db.save(Role::Definition, &a, &left).unwrap();
        db.save(Role::Definition, &b, &right).unwrap();
        db.seal_definitions(&[a, b, literal]).unwrap();
        assert_ne!(db.semantic_version(a).unwrap(), before);
        let changed = db.semantic_version(a).unwrap();
        db.seal_definitions(&[b]).unwrap();
        assert_eq!(db.semantic_version(a).unwrap(), changed);
    }
    #[test]
    fn verifies_a_dirty_cycle_before_reviving_any_of_its_rows() {
        let db = Store::memory().unwrap();
        let a = db.allocate().unwrap();
        let b = db.allocate().unwrap();
        db.save(Role::Metric, &a, &"left".to_owned()).unwrap();
        db.save(Role::Metric, &b, &"right".to_owned()).unwrap();
        db.replace_dependencies(a, [b]).unwrap();
        db.replace_dependencies(b, [a]).unwrap();
        db.invalidate(&[a]).unwrap();
        assert!(db.check_current(a).unwrap());
        assert!(!db.invalidated(a).unwrap());
        assert!(!db.invalidated(b).unwrap());
        db.invalidate(&[a]).unwrap();
        db.save(Role::Metric, &b, &"changed".to_owned()).unwrap();
        assert!(!db.check_current(a).unwrap());
        assert!(db.invalidated(a).unwrap());
    }
    #[test]
    fn type_hashes_follow_constraints_and_batch_forward_references() {
        let db = Store::memory().unwrap();
        let mut base = crate::sets::Node::syntax("Base".into(), "literal");
        base.value = serde_json::json!(1);
        let mut alias = crate::sets::Node::syntax("Alias".into(), "refinement");
        alias.parent = "Base".into();
        // Parent intentionally comes last: map iteration must not lose its edge.
        db.save_batch(Role::Set, &[("Alias", &alias), ("Base", &base)])
            .unwrap();
        let alias_id = db.type_object_id("Alias").unwrap().unwrap();
        let base_id = db.type_object_id("Base").unwrap().unwrap();
        assert!(db.dependencies_of(alias_id).unwrap().contains(&base_id));
        let original = db.semantic_version(alias_id).unwrap();
        base.value = serde_json::json!(2);
        db.save(Role::Set, &"Base", &base).unwrap();
        assert!(!db.check_current(alias_id).unwrap());
        db.save(Role::Set, &"Alias", &alias).unwrap();
        assert_ne!(db.semantic_version(alias_id).unwrap(), original);
        let current = db.semantic_version(alias_id).unwrap();
        db.save(Role::Set, &"Alias", &alias).unwrap();
        assert_eq!(db.semantic_version(alias_id).unwrap(), current);
    }
}

#[cfg(test)]
mod recursive_type_identity_tests {
    use super::*;
    #[test]
    fn recursive_types_keep_identity_across_unrelated_edits_and_partial_flushes() {
        let db = Store::memory().unwrap();
        let mut a = crate::sets::Node::syntax("A".into(), "atom");
        a.primitive = "B".into();
        let mut b = crate::sets::Node::syntax("B".into(), "atom");
        b.primitive = "A".into();
        db.save_batch(Role::Set, &[("A", &a), ("B", &b)]).unwrap();
        let id = db.type_object_id("A").unwrap().unwrap();
        let hash = db.semantic_version(id).unwrap();
        db.project.borrow_mut().as_mut().unwrap().model_revision += 1;
        db.save(Role::Set, &"A", &a).unwrap();
        assert_eq!(hash, db.semantic_version(id).unwrap());
        b.storage = "integer".into();
        db.save(Role::Set, &"B", &b).unwrap();
        assert!(!db.check_current(id).unwrap());
        db.save(Role::Set, &"A", &a).unwrap();
        assert_ne!(hash, db.semantic_version(id).unwrap());
    }
}
