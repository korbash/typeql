//! The saved type of a result, written relative to its formula inputs.
//!
//! A type repeated from an input is one reference to that part of the input.
//! Everything else is a local node, shared inside the block. A child always
//! precedes its parent, so a decoded block cannot contain a cycle. No local
//! index has a meaning outside of its row: an import changes the owner.
use super::{
    identity::{BaseIdentity, NominalDeclKey},
    values::{MetricType, StaticType, MAX_TYPE_NODES},
    Type, TypeId,
};
use crate::sets::Node as SetNode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

type Result<T> = std::result::Result<T, crate::CoreError>;

/// Which set of a cell's signature a reference means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) enum Part {
    /// Facts of a dimension.
    Elements,
    /// Arguments of a metric.
    Domain,
    /// Values of a metric.
    Result,
    /// The declared type of a literal.
    Literal,
}

impl Part {
    /// The static bound of this part. An absent part is a broken reference.
    pub(crate) fn of(self, dtype: &StaticType) -> Option<&Type> {
        match (self, dtype) {
            (Self::Elements, StaticType::Set(dtype)) | (Self::Literal, StaticType::Literal(dtype)) => {
                Some(dtype)
            }
            (Self::Domain, StaticType::Metric(metric)) => Some(&metric.domain),
            (Self::Result, StaticType::Metric(metric)) => Some(&metric.result),
            _ => None,
        }
    }

    fn all(dtype: &StaticType) -> impl Iterator<Item = (Self, &Type)> {
        [Self::Elements, Self::Literal, Self::Domain, Self::Result]
            .into_iter()
            .filter_map(move |part| Some((part, part.of(dtype)?)))
    }
}

type Ix = u32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum TypeNode {
    /// The static bound of an input part. It says nothing about which facts
    /// of that bound the input keeps, so equal bounds may always share it.
    #[serde(rename = "i")]
    Input(u32, Part),
    #[serde(rename = "a")]
    Absent,
    #[serde(rename = "b")]
    Base(BaseIdentity),
    #[serde(rename = "s")]
    Subset {
        declaration: NominalDeclKey,
        parent: Ix,
        family: Option<NominalDeclKey>,
    },
    #[serde(rename = "n")]
    Set(SetNode<Ix>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Set(Ix),
    Metric(Ix, Ix),
    Literal(Ix),
    Namespace,
    Callable,
    Scope,
    Composition(Vec<(String, Shape)>),
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Signature {
    shape: Shape,
    types: Vec<TypeNode>,
}

struct Writer {
    imports: HashMap<TypeId, (u32, Part)>,
    known: HashMap<TypeId, Ix>,
    types: Vec<TypeNode>,
}

impl Writer {
    fn push(&mut self, node: TypeNode) -> Result<Ix> {
        let index = self.types.len();
        if index >= MAX_TYPE_NODES {
            return Err(crate::CoreError::Internal("type block exceeds its limit".into()));
        }
        self.types.push(node);
        Ok(index as Ix)
    }

    // The depth of a type is bounded by its tree size, and a union or
    // product is flat. Interned nodes are visited once per block.
    fn write(&mut self, dtype: &Type) -> Result<Ix> {
        let id = dtype.identity();
        if let Some(index) = self.known.get(&id) {
            return Ok(*index);
        }
        let node = match (self.imports.get(&id), dtype) {
            (Some((slot, part)), _) => TypeNode::Input(*slot, *part),
            (None, Type::Absent) => TypeNode::Absent,
            (None, Type::Base(base)) => TypeNode::Base(base.clone()),
            (None, Type::OpaqueSubset(subset)) => TypeNode::Subset {
                declaration: subset.declaration.clone(),
                parent: self.write(&subset.parent)?,
                family: subset.family.clone(),
            },
            (None, Type::Set(set)) => {
                TypeNode::Set(set.as_ref().clone().try_map_refs(|child| self.write(&child))?)
            }
        };
        let index = self.push(node)?;
        self.known.insert(id, index);
        Ok(index)
    }

    fn shape(&mut self, dtype: &StaticType) -> Result<Shape> {
        Ok(match dtype {
            StaticType::Set(dtype) => Shape::Set(self.write(dtype)?),
            StaticType::Metric(metric) => {
                Shape::Metric(self.write(&metric.domain)?, self.write(&metric.result)?)
            }
            StaticType::Literal(dtype) => Shape::Literal(self.write(dtype)?),
            StaticType::Namespace => Shape::Namespace,
            StaticType::Callable => Shape::Callable,
            StaticType::Scope => Shape::Scope,
            StaticType::Composition(members) => Shape::Composition(
                members
                    .iter()
                    .map(|(name, member)| Ok((name.clone(), self.shape(member)?)))
                    .collect::<Result<_>>()?,
            ),
            StaticType::Error => Shape::Error,
        })
    }
}

fn broken(message: impl std::fmt::Display) -> crate::CoreError {
    crate::CoreError::Storage(format!("invalid type block: {message}"))
}

impl Signature {
    /// `inputs` gives the static type of a cell slot and nothing for a name.
    /// The first matching slot is used, so the bytes depend only on the row.
    pub(crate) fn write<'a>(
        dtype: &StaticType,
        inputs: impl Iterator<Item = Option<&'a StaticType>>,
    ) -> Result<Self> {
        let mut imports = HashMap::new();
        for (slot, input) in inputs.enumerate() {
            let Some(input) = input else { continue };
            for (part, dtype) in Part::all(input) {
                // A single base is as short as the reference to it.
                if !matches!(dtype, Type::Absent | Type::Base(BaseIdentity::Builtin(_))) {
                    imports.entry(dtype.identity()).or_insert((slot as u32, part));
                }
            }
        }
        let mut writer = Writer { imports, known: HashMap::new(), types: Vec::new() };
        let shape = writer.shape(dtype)?;
        Ok(Self { shape, types: writer.types })
    }

    pub(crate) fn read<'a>(
        self,
        input: impl Fn(u32) -> Option<&'a StaticType>,
    ) -> Result<StaticType> {
        if self.types.len() > MAX_TYPE_NODES {
            return Err(broken("too many nodes"));
        }
        let mut used = vec![false; self.types.len()];
        let mut types: Vec<Type> = Vec::with_capacity(self.types.len());
        for node in self.types {
            let mut child = |index: Ix| -> Result<Type> {
                let dtype = types
                    .get(index as usize)
                    .ok_or_else(|| broken(format_args!("node {index} does not precede its parent")))?;
                used[index as usize] = true;
                Ok(dtype.clone())
            };
            let dtype = match node {
                TypeNode::Input(slot, part) => input(slot)
                    .and_then(|dtype| part.of(dtype))
                    .ok_or_else(|| broken(format_args!("input {slot} has no {part:?}")))?
                    .clone(),
                TypeNode::Absent => Type::Absent,
                TypeNode::Base(base) => Type::Base(base),
                TypeNode::Subset { declaration, parent, family } => {
                    let parent = child(parent)?;
                    match family {
                        Some(family) => Type::family_member(family, declaration, parent),
                        None => Type::subset(declaration, parent),
                    }
                }
                TypeNode::Set(node) => node.try_map_refs(child)?.into(),
            };
            if dtype.tree_size() > MAX_TYPE_NODES {
                return Err(broken("expanded type is too large"));
            }
            types.push(dtype);
        }
        let dtype = Self::shape(self.shape, &types, &mut used)?;
        if let Some(index) = used.iter().position(|used| !used) {
            return Err(broken(format_args!("node {index} is unreachable")));
        }
        Ok(dtype)
    }

    fn shape(shape: Shape, types: &[Type], used: &mut [bool]) -> Result<StaticType> {
        let mut root = |index: Ix| -> Result<Type> {
            let dtype = types
                .get(index as usize)
                .ok_or_else(|| broken(format_args!("missing root {index}")))?;
            used[index as usize] = true;
            Ok(dtype.clone())
        };
        Ok(match shape {
            Shape::Set(elements) => StaticType::Set(root(elements)?),
            Shape::Metric(domain, result) => StaticType::Metric(MetricType {
                domain: root(domain)?,
                result: root(result)?,
            }),
            Shape::Literal(dtype) => StaticType::Literal(root(dtype)?),
            Shape::Namespace => StaticType::Namespace,
            Shape::Callable => StaticType::Callable,
            Shape::Scope => StaticType::Scope,
            Shape::Composition(members) => StaticType::Composition(
                members
                    .into_iter()
                    .map(|(name, member)| Ok((name, Self::shape(member, types, used)?)))
                    .collect::<Result<_>>()?,
            ),
            Shape::Error => StaticType::Error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::identity::BuiltinKind;

    fn named(name: &str) -> Type {
        Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "shop".into(),
            name: name.into(),
        }))
    }
    fn write(dtype: &StaticType, inputs: &[Option<StaticType>]) -> Signature {
        Signature::write(dtype, inputs.iter().map(Option::as_ref)).unwrap()
    }
    fn read(signature: Signature, inputs: &[Option<StaticType>]) -> Result<StaticType> {
        signature.read(|slot| inputs.get(slot as usize)?.as_ref())
    }

    #[test]
    fn a_shared_product_is_stored_once_and_an_input_type_is_one_reference() -> Result<()> {
        let mut dtype = named("Item");
        for _ in 0..10 {
            dtype = Type::positioned(vec![dtype.clone(), dtype]);
        }
        let set = StaticType::Set(dtype);
        let local = write(&set, &[]);
        assert_eq!(local.types.len(), 11);
        assert_eq!(read(local.clone(), &[])?.identity(), set.identity());

        let inputs = [None, Some(set.clone())];
        let imported = write(&set, &inputs);
        assert_eq!(imported.types, [TypeNode::Input(1, Part::Elements)]);
        assert_eq!(read(imported, &inputs)?.identity(), set.identity());
        Ok(())
    }

    /// Two publications and a reference: every row names only its own inputs.
    #[test]
    fn a_chain_of_imports_changes_the_owner_of_a_slot() -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let metric = |domain: Type, result: Type| StaticType::Metric(MetricType { domain, result });
        let user = StaticType::Set(named("User"));
        let deal = StaticType::Set(named("Deal"));
        let partner = metric(named("Deal"), named("User").union(&null)?);
        let first = [Some(deal.clone()), Some(partner.clone())];
        let published = write(&partner, &first);
        assert_eq!(
            published.types,
            [TypeNode::Input(0, Part::Elements), TypeNode::Input(1, Part::Result)]
        );
        // The second publication has its inputs in another order.
        let second = [Some(partner.clone()), Some(deal)];
        let repeated = write(&partner, &second);
        assert_ne!(repeated, published);
        for (row, inputs) in [(published.clone(), &first), (repeated, &second)] {
            assert_eq!(read(row, inputs)?.identity(), partner.identity());
        }
        // Reading a row against the inputs of another owner is an error or
        // another type, never silently the same answer.
        let wrong = [Some(user), Some(partner.clone())];
        assert_ne!(read(published, &wrong)?.identity(), partner.identity());
        Ok(())
    }

    #[test]
    fn broken_rows_are_rejected() {
        let set = Some(StaticType::Set(named("Item")));
        let row = |types: Vec<TypeNode>, root| Signature { shape: Shape::Set(root), types };
        let union = |parts| TypeNode::Set(SetNode::Union { parts });
        for (case, signature) in [
            ("no such slot", row(vec![TypeNode::Input(5, Part::Elements)], 0)),
            ("a name slot", row(vec![TypeNode::Input(1, Part::Elements)], 0)),
            ("another part", row(vec![TypeNode::Input(0, Part::Result)], 0)),
            ("no root", row(vec![TypeNode::Absent], 1)),
            ("a self reference", row(vec![union(vec![0])], 0)),
            ("a cycle", row(vec![union(vec![1]), union(vec![0])], 1)),
            ("an unreachable node", row(vec![TypeNode::Absent, TypeNode::Absent], 1)),
        ] {
            assert!(read(signature, &[set.clone(), None]).is_err(), "{case}");
        }
        // 2^17 leaves in 18 nodes: the size is checked before use.
        let mut types = vec![TypeNode::Absent];
        for index in 0..17 {
            let field = |name: &str| crate::sets::Component { name: name.into(), dtype: index };
            types.push(TypeNode::Set(SetNode::Product { fields: vec![field("1"), field("2")] }));
        }
        assert!(read(row(types, 17), &[]).is_err());
    }
}
