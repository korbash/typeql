//! Typed row codecs. JSON values occur only as actual literals/transport data.
use super::*;
use crate::{catalog, formula, sets, sources, types};
// The current application carrier is evaluation metadata, separate from a
// declaration's formula and logical domain. Rebasing it must not rewrite the model.
pub(super) const POSITIONS: TableDefinition<u64, &[u8]> =
    TableDefinition::new("declarations.positions");
pub(super) const CARRIERS: TableDefinition<u64, u64> =
    TableDefinition::new("declarations.carriers");

pub(crate) trait Codec: Serialize + DeserializeOwned + Sized {
    type Body: Serialize + DeserializeOwned;
    fn stored(&self, store: &Store, role: Role, key: &[u8]) -> Result<Self::Body>;
    fn restored(body: Self::Body, store: &Store, role: Role, id: u64, key: &[u8]) -> Result<Self>;
    fn dependencies(&self, _store: &Store, _role: Role, _key: &[u8]) -> Result<Vec<u64>> {
        Ok(Vec::new())
    }
    fn stored_dependencies(
        _body: &Self::Body,
        _store: &Store,
        _role: Role,
        _key: &[u8],
    ) -> Result<Option<Vec<u64>>> {
        Ok(None)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum TypeRef {
    Id(u64),
    Primitive(String),
}
impl Default for TypeRef {
    fn default() -> Self {
        Self::Primitive(String::new())
    }
}
impl Store {
    fn type_ref(&self, key: &str) -> Result<TypeRef> {
        Ok(match self.lookup(Role::Set, key)? {
            Some(id) => TypeRef::Id(id),
            None => TypeRef::Primitive(key.to_owned()),
        })
    }
    fn type_name(&self, reference: TypeRef) -> Result<String> {
        match reference {
            TypeRef::Primitive(key) => Ok(key),
            TypeRef::Id(id) => read!(self, tx, {
                let keys = tx
                    .open_table(TYPE_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let key = keys
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .ok_or_else(|| {
                        crate::CoreError::Storage(format!("missing dimension key {id}"))
                    })?;
                Ok(key.value().to_owned())
            }),
        }
    }
    fn snapshot_source(&self, source: &catalog::Source) -> Result<u64> {
        if let Some(id) = source
            .extra
            .get("source_id")
            .and_then(serde_json::Value::as_u64)
        {
            return Ok(id);
        }
        let mut data = source.clone();
        let input = data
            .input
            .take()
            .map(|s| self.snapshot_source(&s))
            .transpose()?;
        let alternatives = std::mem::take(&mut data.alternatives)
            .iter()
            .map(|s| self.snapshot_source(s))
            .collect::<Result<_>>()?;
        let branches = std::mem::take(&mut data.branches)
            .iter()
            .map(|s| self.snapshot_source(s))
            .collect::<Result<_>>()?;
        self.intern(
            Role::Source,
            &sources::Record {
                data,
                input,
                alternatives,
                branches,
            },
        )
    }
}
fn refs(
    store: &Store,
    keys: impl IntoIterator<Item = String>,
    mut ids: Vec<u64>,
) -> Result<Vec<u64>> {
    for key in keys {
        if let TypeRef::Id(id) = store.type_ref(&key)? {
            ids.push(id);
        }
    }
    ids.retain(|id| *id != 0);
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}
impl<T: Codec> Codec for Rc<T> {
    type Body = T::Body;
    fn stored(&self, s: &Store, r: Role, k: &[u8]) -> Result<Self::Body> {
        self.as_ref().stored(s, r, k)
    }
    fn restored(b: Self::Body, s: &Store, r: Role, id: u64, k: &[u8]) -> Result<Self> {
        T::restored(b, s, r, id, k).map(Rc::new)
    }
    fn dependencies(&self, s: &Store, r: Role, k: &[u8]) -> Result<Vec<u64>> {
        self.as_ref().dependencies(s, r, k)
    }
}

impl<T> sets::Node<T> {
    pub(super) fn map_types<U>(self, mut f: impl FnMut(T) -> Result<U>) -> Result<sets::Node<U>> {
        Ok(sets::Node {
            key: self.key,
            tag: self.tag,
            name: self.name,
            parts: self.parts.into_iter().map(&mut f).collect::<Result<_>>()?,
            parent: f(self.parent)?,
            left: f(self.left)?,
            right: f(self.right)?,
            primitive: f(self.primitive)?,
            schema: self.schema,
            storage: self.storage,
            value: self.value,
            singleton: self.singleton,
            temporal: self.temporal,
            unit: self.unit,
            step: self.step,
            predicate: self.predicate,
            base_union: self.base_union,
            fields: self
                .fields
                .into_iter()
                .map(|c| {
                    Ok(sets::Component {
                        name: c.name,
                        dtype: f(c.dtype)?,
                        path: c.path,
                    })
                })
                .collect::<Result<_>>()?,
        })
    }
}
impl Codec for sets::Node {
    type Body = sets::Node<TypeRef>;
    fn stored(&self, s: &Store, _: Role, _: &[u8]) -> Result<Self::Body> {
        let mut body = self.clone().map_types(|k| s.type_ref(&k))?;
        body.key.clear();
        Ok(body)
    }
    fn restored(b: Self::Body, s: &Store, _: Role, _: u64, k: &[u8]) -> Result<Self> {
        let mut node = b.map_types(|r| s.type_name(r))?;
        node.key = decode(k)?;
        Ok(node)
    }
    fn dependencies(&self, s: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        refs(
            s,
            self.parts
                .iter()
                .chain([&self.parent, &self.left, &self.right, &self.primitive])
                .chain(self.fields.iter().map(|f| &f.dtype))
                .cloned(),
            Vec::new(),
        )
    }
}
impl<T> catalog::Metric<T> {
    fn map_types<U>(self, mut f: impl FnMut(T) -> Result<U>) -> Result<catalog::Metric<U>> {
        let mut refinements = |items: Vec<catalog::Refinement<T>>| {
            items
                .into_iter()
                .map(|v| {
                    Ok(catalog::Refinement {
                        target: f(v.target)?,
                        subtype: f(v.subtype)?,
                        preserve_null: v.preserve_null,
                    })
                })
                .collect::<Result<Vec<_>>>()
        };
        let true_refinements = refinements(self.true_refinements)?;
        let false_refinements = refinements(self.false_refinements)?;
        let a = self.annotations;
        let annotations = catalog::Annotations {
            definition: a.definition,
            source_definition: a.source_definition,
            materialization_definition: a.materialization_definition,
            materialization: a.materialization,
            materialization_origin: a.materialization_origin,
            is_result: a.is_result,
            components: a.components,
            physical: a
                .physical
                .map(|p| -> Result<_> {
                    Ok(catalog::MetricPhysical {
                        table: p.table,
                        column: p.column,
                        source_name: p.source_name,
                        unique: p.unique,
                        nullable: p.nullable,
                        grain: p.grain,
                        r#type: p.r#type.map(&mut f).transpose()?,
                        semantic_type: p.semantic_type.map(&mut f).transpose()?,
                    })
                })
                .transpose()?,
        };
        Ok(catalog::Metric {
            id: self.id,
            project_id: self.project_id,
            annotations,
            shape: self.shape,
            dtype: f(self.dtype)?,
            returns: f(self.returns)?,
            source_id: self.source_id,
            expression: self.expression,
            formula: self.formula,
            plan: self.plan,
            name: self.name,
            doc: self.doc,
            nullable: self.nullable,
            unique: self.unique,
            unused: self.unused,
            unused_origins: self.unused_origins,
            fields: self.fields,
            semantic_fields: self.semantic_fields,
            ordered_fields: self.ordered_fields,
            parents: self.parents,
            true_refinements,
            false_refinements,
        })
    }
}
impl Codec for catalog::Metric {
    type Body = catalog::Metric<TypeRef>;
    fn stored(&self, s: &Store, _: Role, _: &[u8]) -> Result<Self::Body> {
        let mut metric = self.clone();
        s.position_metric(&mut metric, true)?;
        metric.map_types(|k| s.type_ref(&k))
    }
    fn restored(b: Self::Body, s: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        let mut metric = b.map_types(|r| s.type_name(r))?;
        s.position_metric(&mut metric, false)?;
        Ok(metric)
    }
    fn dependencies(&self, s: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        let mut ids = vec![self.source_id];
        for location in self
            .annotations
            .definition
            .iter()
            .chain(&self.annotations.source_definition)
            .chain(&self.annotations.materialization_definition)
        {
            ids.push(s.file(&location.path, None)?);
        }
        ids.extend(self.project_id);
        ids.extend(self.plan);
        ids.extend(self.expression.map(|n| n as u64));
        ids.extend(self.formula.map(|n| n as u64));
        ids.extend(
            self.parents
                .iter()
                .chain(&self.ordered_fields)
                .chain(self.fields.values())
                .chain(self.semantic_fields.values())
                .copied(),
        );
        ids.extend(self.annotations.materialization_origin);
        ids.extend(self.annotations.components.iter());
        let physical = self
            .annotations
            .physical
            .iter()
            .flat_map(|p| p.r#type.iter().chain(p.semantic_type.iter()))
            .cloned();
        refs(
            s,
            [self.dtype.clone(), self.returns.clone()]
                .into_iter()
                .chain(physical)
                .chain(
                    self.true_refinements
                        .iter()
                        .chain(&self.false_refinements)
                        .flat_map(|r| [r.target.clone(), r.subtype.clone()]),
                ),
            ids,
        )
    }
}
impl<T, S> catalog::Plan<T, S> {
    fn map_types<U, R>(
        self,
        mut t: impl FnMut(T) -> Result<U>,
        mut source: impl FnMut(S) -> Result<R>,
    ) -> Result<catalog::Plan<U, R>> {
        Ok(catalog::Plan {
            id: self.id,
            tag: self.tag,
            name: self.name,
            schema: self
                .schema
                .into_iter()
                .map(|c| {
                    Ok(catalog::Column {
                        name: c.name,
                        kind: c.kind,
                        nullable: c.nullable,
                        unique: c.unique,
                        physical: c.physical,
                        expression: c.expression,
                        formula: c.formula,
                        unused: c.unused,
                        value_type: c.value_type,
                        type_key: c.type_key.map(&mut t).transpose()?,
                        description: c.description,
                    })
                })
                .collect::<Result<_>>()?,
            identity: self.identity,
            fact_domain: self.fact_domain,
            table: self.table,
            reverse: self.reverse,
            input: self.input,
            left: self.left,
            right: self.right,
            branches: self.branches,
            conditions: self.conditions,
            rows: self.rows,
            result_source: self.result_source.map(&mut source).transpose()?,
            variants: self.variants,
            projections: self.projections,
        })
    }
}
impl Codec for catalog::Plan {
    type Body = catalog::Plan<TypeRef, u64>;
    fn stored(&self, s: &Store, _: Role, _: &[u8]) -> Result<Self::Body> {
        self.clone()
            .map_types(|k| s.type_ref(&k), |v| s.snapshot_source(&v))
    }
    fn restored(b: Self::Body, s: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        b.map_types(|r| s.type_name(r), |id| s.source(id, &mut HashSet::new()))
    }
    fn dependencies(&self, s: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        let mut ids = Vec::new();
        ids.extend(
            [self.reverse, self.input, self.left, self.right]
                .into_iter()
                .flatten()
                .map(|id| id as u64),
        );
        ids.extend(
            self.branches
                .iter()
                .chain(&self.conditions)
                .map(|id| *id as u64),
        );
        for c in &self.schema {
            ids.extend(c.expression.map(|id| id as u64));
            ids.extend(c.formula.map(|id| id as u64));
        }
        if let Some(source) = &self.result_source {
            ids.push(s.snapshot_source(source)?);
        }
        refs(
            s,
            self.schema.iter().filter_map(|c| c.type_key.clone()),
            ids,
        )
    }
}
impl Codec for types::Dimension {
    type Body = types::Dimension<TypeRef>;
    fn stored(&self, s: &Store, _: Role, _: &[u8]) -> Result<Self::Body> {
        Ok(types::Dimension {
            id: self.id,
            key: s.type_ref(&self.key)?,
            name: self.name.clone(),
            kind: self.kind.clone(),
            base: self.base,
            properties: self.properties.clone(),
        })
    }
    fn restored(b: Self::Body, s: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(types::Dimension {
            id: b.id,
            key: s.type_name(b.key)?,
            name: b.name,
            kind: b.kind,
            base: b.base,
            properties: b.properties,
        })
    }
    fn dependencies(&self, s: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        refs(
            s,
            [self.key.clone()],
            self.base.into_iter().map(|id| id as u64).collect(),
        )
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct StoredExpression {
    metadata: formula::Metadata,
    operation: formula::Expression,
}
fn valid_source(source: &catalog::Source) -> bool {
    !source.extra.contains_key("_runtime")
        && source.input.as_deref().is_none_or(valid_source)
        && source
            .alternatives
            .iter()
            .chain(&source.branches)
            .all(valid_source)
}
fn valid_formula_source(source: &formula::FormulaSource) -> bool {
    match source {
        formula::FormulaSource::Runtime { .. } => false,
        formula::FormulaSource::Stored { .. } => true,
        formula::FormulaSource::Data(v) => valid_source(v),
    }
}
impl Codec for formula::Expression {
    type Body = StoredExpression;
    fn stored(&self, _: &Store, _: Role, _: &[u8]) -> Result<Self::Body> {
        use formula::Expression as E;
        let mut operation = self.clone();
        let metadata = std::mem::take(operation.meta_mut());
        let source = match &operation {
            E::InQuery {
                candidate_source, ..
            } => Some(candidate_source),
            E::MetricRelation { value_source, .. } => Some(value_source),
            E::Aggregate { metric_source, .. } => metric_source.as_ref(),
            E::Top { input_source, .. } => input_source.as_ref(),
            _ => None,
        };
        if source.is_some_and(|s| !valid_formula_source(s))
            || metadata
                .source_type
                .as_ref()
                .is_some_and(|s| !valid_formula_source(s))
        {
            return Err("transient Lua handle in formula source".into());
        }
        Ok(StoredExpression {
            metadata,
            operation,
        })
    }
    fn restored(mut b: Self::Body, _: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        *b.operation.meta_mut() = b.metadata;
        Ok(b.operation)
    }
    fn dependencies(&self, _: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        let mut ids = Vec::new();
        let mut node = self.clone();
        node.map_links(true, &mut |id, _| {
            ids.push(id as u64);
            Ok(id)
        })?;
        ids.extend(node.meta().plan.map(|id| id as u64));
        ids.extend(node.meta().target_plan.map(|id| id as u64));
        // Stored source objects are references rather than formula children.
        use formula::{Expression as E, FormulaSource as S};
        let source = match &node {
            E::InQuery {
                candidate_source, ..
            } => Some(candidate_source),
            E::MetricRelation { value_source, .. } => Some(value_source),
            E::Aggregate { metric_source, .. } => metric_source.as_ref(),
            E::Top { input_source, .. } => input_source.as_ref(),
            _ => None,
        };
        for source in source.into_iter().chain(node.meta().source_type.as_ref()) {
            if let S::Stored { source_id } = source {
                ids.push(*source_id);
            }
        }
        ids.retain(|id| *id != 0);
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Fact {
    operation: Role,
    left_id: u64,
    right_id: Option<u64>,
    result: bool,
}
impl Codec for bool {
    type Body = Fact;
    fn stored(&self, _: &Store, role: Role, key: &[u8]) -> Result<Fact> {
        let (left_id, right_id) = if role == Role::EmptyFact {
            (decode(key)?, None)
        } else {
            let (a, b) = decode::<(u64, u64)>(key)?;
            (a, Some(b))
        };
        Ok(Fact {
            operation: role,
            left_id,
            right_id,
            result: *self,
        })
    }
    fn restored(b: Fact, _: &Store, r: Role, _: u64, k: &[u8]) -> Result<bool> {
        let expected = b.result.stored_dummy(r, k)?;
        if b.operation != r || b.left_id != expected.0 || b.right_id != expected.1 {
            return Err("fact key mismatch".into());
        }
        Ok(b.result)
    }
    fn dependencies(&self, _: &Store, role: Role, key: &[u8]) -> Result<Vec<u64>> {
        if role == Role::EmptyFact {
            Ok(vec![decode(key)?])
        } else {
            let (a, b) = decode(key)?;
            Ok(vec![a, b])
        }
    }
}
trait FactKey {
    fn stored_dummy(&self, role: Role, key: &[u8]) -> Result<(u64, Option<u64>)>;
}
impl FactKey for bool {
    fn stored_dummy(&self, r: Role, k: &[u8]) -> Result<(u64, Option<u64>)> {
        if r == Role::EmptyFact {
            Ok((decode(k)?, None))
        } else {
            let (a, b) = decode(k)?;
            Ok((a, Some(b)))
        }
    }
}

// Declaration data is already a transport value. Its shape is normalized at
// the declaration boundary; no typed record is converted through JSON here.
impl Codec for serde_json::Value {
    type Body = Self;
    fn stored(&self, s: &Store, r: Role, k: &[u8]) -> Result<Self> {
        let mut body = self.clone();
        if r == Role::Declaration {
            if body["definition"].is_object() {
                let id: u64 = decode(k)?;
                let mut location = body["definition"].clone();
                s.position_definition(&mut location, true)?;
                let bytes = encode(&location)?;
                s.write(|tx| {
                    let mut positions = tx
                        .open_table(POSITIONS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    if positions
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_none_or(|old| old.value() != bytes.as_slice())
                    {
                        positions
                            .insert(id, bytes.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        s.changed.set(true);
                    }
                    Ok(())
                })?;
                body.as_object_mut().unwrap().remove("definition");
            }
            if let Some(domain) = body["application"]["domain"].as_u64() {
                let id: u64 = decode(k)?;
                s.write(|tx| {
                    let mut carriers = tx
                        .open_table(CARRIERS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    if carriers
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_none_or(|old| old.value() != domain)
                    {
                        carriers
                            .insert(id, domain)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        s.changed.set(true);
                    }
                    Ok(())
                })?;
                if let Some(application) = body["application"].as_object_mut() {
                    application.remove("domain");
                }
            }
        }
        let key = decode(k)?;
        Store::dehydrate(r, &key, &mut body, |key| s.lookup(Role::Set, key))?;
        if has_runtime(r, &body) {
            return Err("transient Lua handle in object".into());
        }
        Ok(body)
    }
    fn restored(mut b: Self, s: &Store, r: Role, id: u64, k: &[u8]) -> Result<Self> {
        if r == Role::Declaration {
            let location = read!(s, tx, {
                Ok(tx
                    .open_table(POSITIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<serde_json::Value>(r.value()))
                    .transpose()?)
            })?;
            if let Some(mut location) = location {
                s.position_owner_line(id, &mut location)?;
                s.position_definition(&mut location, false)?;
                b["definition"] = location;
            }
            let carrier = read!(s, tx, {
                Ok(tx
                    .open_table(CARRIERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| r.value()))
            })?;
            if let Some(carrier) = carrier {
                b["application"]["domain"] = serde_json::json!(carrier);
            }
        }
        let key: serde_json::Value = decode(k)?;
        s.hydrate(r, &key, &mut b)?;
        Ok(b)
    }
    fn dependencies(&self, s: &Store, r: Role, k: &[u8]) -> Result<Vec<u64>> {
        let mut ids =
            Store::record_dependencies(r, &decode(k)?, self, |key| s.lookup(Role::Set, key))?;
        if r == Role::Declaration {
            if let Some(path) = self["definition"]["path"].as_str() {
                ids.push(s.file(path, None)?);
            }
        }
        Ok(ids)
    }
}

macro_rules! plain {
    ($ty:ty, $deps:expr) => {
        impl Codec for $ty {
            type Body = Self;
            fn stored(&self, _: &Store, _: Role, _: &[u8]) -> Result<Self> {
                Ok(self.clone())
            }
            fn restored(b: Self, _: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
                Ok(b)
            }
            fn dependencies(&self, s: &Store, r: Role, k: &[u8]) -> Result<Vec<u64>> {
                ($deps)(self, s, r, k)
            }
        }
    };
}
plain!(String, |_: &String, _: &Store, _: Role, _: &[u8]| Ok(
    Vec::new()
));
plain!(Scope, |v: &Scope, _: &Store, _: Role, _: &[u8]| Ok(v
    .parent_id
    .into_iter()
    .chain(v.imports.iter().copied())
    .collect()));
// Local bindings keep their explicit target when namespace imports change.
// Lookup computations depend on the scope; the binding itself depends only on
// its target and source. Rebuilding a scope explicitly removes its old names.
impl Codec for Binding {
    type Body = Self;
    fn stored(&self, s: &Store, _: Role, _: &[u8]) -> Result<Self> {
        let mut row = self.clone();
        s.position_native_binding(&mut row, true)?;
        Ok(row)
    }
    fn restored(mut row: Self, s: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        s.position_native_binding(&mut row, false)?;
        Ok(row)
    }
    fn dependencies(&self, _: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        Ok([Some(self.target_id), self.file_id]
            .into_iter()
            .flatten()
            .collect())
    }
}
impl Codec for Function {
    type Body = Self;
    fn stored(&self, s: &Store, _: Role, _: &[u8]) -> Result<Self> {
        let mut row = self.clone();
        s.position_native_function(&mut row, true)?;
        Ok(row)
    }
    fn restored(mut row: Self, s: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        s.position_native_function(&mut row, false)?;
        Ok(row)
    }
    fn dependencies(&self, _: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        Ok([Some(self.scope_id), self.file_id, self.returns_id]
            .into_iter()
            .flatten()
            .collect())
    }
}
plain!(
    catalog::DimensionSource,
    |v: &catalog::DimensionSource, s: &Store, _: Role, k: &[u8]| {
        let (project, key): (u64, String) = decode(k)?;
        refs(
            s,
            [key],
            [
                Some(project),
                v.plan,
                v.expression.map(|id| id as u64),
                v.source_id,
            ]
            .into_iter()
            .flatten()
            .collect(),
        )
    }
);
impl Codec for sources::Record {
    type Body = Self;
    fn stored(&self, _: &Store, _: Role, _: &[u8]) -> Result<Self> {
        if !valid_source(&self.data) {
            return Err("transient Lua source handle".into());
        }
        Ok(self.clone())
    }
    fn restored(b: Self, _: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(b)
    }
    fn dependencies(&self, _: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        Ok(self
            .input
            .into_iter()
            .chain(self.alternatives.iter().copied())
            .chain(self.branches.iter().copied())
            .chain(self.data.id.map(|id| id as u64))
            .chain(self.data.dimension_filter.map(|id| id as u64))
            .chain(self.data.dimensions.iter().map(|id| *id as u64))
            .chain(self.data.dimension_metrics.iter().copied())
            .chain(self.data.conditions.iter().copied())
            .collect())
    }
}

#[cfg(test)]
mod propagation_metadata_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rebasing_a_declaration_carrier_keeps_its_payload_and_version() {
        let db = Store::memory().unwrap();
        let id = db.allocate().unwrap();
        let mut value = json!({"name":"field","project":900,"domain":"1","result":"1","application":{"domain":700,"value":800}});
        db.save(Role::Declaration, &id, &value).unwrap();
        let before = db.record_bytes(Role::Declaration, &id).unwrap();
        db.stats();
        db.reset_request();
        value["application"]["domain"] = json!(701);
        db.save(Role::Declaration, &id, &value).unwrap();
        assert_eq!(before, db.record_bytes(Role::Declaration, &id).unwrap());
        let restored: serde_json::Value = db.load(Role::Declaration, &id).unwrap().unwrap();
        assert_eq!(restored["application"]["domain"], 701);
        assert_eq!(db.stats()["model_writes"], 0);
        assert!(!db.dependencies_of(id).unwrap().contains(&700));
        assert!(db.dependencies_of(id).unwrap().contains(&701));
    }
}
