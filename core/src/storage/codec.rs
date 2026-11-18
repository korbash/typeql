//! Typed row codecs. JSON values occur only as actual literals/transport data.
use super::*;
use crate::{catalog, formula, sets, sources};
pub(crate) trait Codec: Serialize + DeserializeOwned + Sized {
    type Body: Serialize + DeserializeOwned;
    fn stored(&self, store: &Store, role: Role, key: &[u8]) -> Result<Self::Body>;
    fn restored(body: Self::Body, store: &Store, role: Role, id: u64, key: &[u8]) -> Result<Self>;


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

impl<T: Codec> Codec for Rc<T> {
    type Body = T::Body;
    fn stored(&self, s: &Store, r: Role, k: &[u8]) -> Result<Self::Body> {
        self.as_ref().stored(s, r, k)
    }
    fn restored(b: Self::Body, s: &Store, r: Role, id: u64, k: &[u8]) -> Result<Self> {
        T::restored(b, s, r, id, k).map(Rc::new)
    }

}

impl<T> sets::Node<T> {
    pub(super) fn map_types<U>(self, mut f: impl FnMut(T) -> Result<U>) -> Result<sets::Node<U>> {
        Ok(sets::Node {
            key: self.key,
            tag: self.tag,
            name: self.name,
            namespace: self.namespace,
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
        if r==Role::Declaration {s.position_definition(&mut body,true)?;}
        let key = decode(k)?;
        Store::dehydrate(r, &key, &mut body, |key| s.lookup(Role::Set, key))?;
        if has_runtime(r, &body) {
            return Err("transient Lua handle in object".into());
        }
        Ok(body)
    }
    fn restored(mut b: Self, s: &Store, r: Role, id: u64, k: &[u8]) -> Result<Self> {
        if r==Role::Declaration {s.position_owner_line(id,&mut b["definition"])?;s.position_definition(&mut b,false)?;}
        let key: serde_json::Value = decode(k)?;
        s.hydrate(r, &key, &mut b)?;
        Ok(b)
    }

}

macro_rules! plain {
    ($ty:ty) => { impl Codec for $ty { type Body=Self;
        fn stored(&self,_:&Store,_:Role,_:&[u8])->Result<Self>{Ok(self.clone())}
        fn restored(body:Self,_:&Store,_:Role,_:u64,_:&[u8])->Result<Self>{Ok(body)}
    }};
}
plain!(String);
plain!(Scope);
plain!(catalog::DimensionSource);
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

}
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

}

