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
            (Self::Elements, StaticType::Set(dtype))
            | (Self::Literal, StaticType::Literal(dtype)) => Some(dtype),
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

/// A slot is interpreted in the formula owning this row. It is never
/// substituted into an importing formula's local node array.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Ref {
    #[serde(rename = "l")]
    Local(Ix),
    #[serde(rename = "p")]
    PartOf { slot: Ix, part: Part },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum TypeNode {
    #[serde(rename = "a")]
    Absent,
    #[serde(rename = "b")]
    Base(BaseIdentity),
    #[serde(rename = "s")]
    Subset {
        declaration: NominalDeclKey,
        parent: Ref,
        family: Option<NominalDeclKey>,
    },
    #[serde(rename = "n")]
    Set(SetNode<Ref>),
    #[serde(rename = "r")]
    Refine { base: Ref, test: Ix },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Condition {
    Builtin(crate::sets::Predicate),
    /// The condition reads a value, independently of any imported type.
    IsTrue(Ix),
}

/// Both slots are relative to the owning set. During decoding the storage
/// layer resolves them to that formula's input addresses before any import.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Filter {
    pub input: Ix,
    pub predicate: Ix,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Set(Ref),
    Metric(Ref, Ref),
    Literal(Ref),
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
    conditions: Vec<Condition>,
}

#[derive(Default)]
struct Writer {
    imports: HashMap<TypeId, Ref>,
    known: HashMap<TypeId, Ref>,
    types: Vec<TypeNode>,
    conditions: Vec<Condition>,
}

fn broken(message: impl std::fmt::Display) -> crate::CoreError {
    crate::CoreError::Storage(format!("invalid type block: {message}"))
}

impl Writer {
    fn push(&mut self, node: TypeNode) -> Result<Ref> {
        let index = self.types.len();
        if index >= MAX_TYPE_NODES {
            return Err(broken("too many nodes"));
        }
        self.types.push(node);
        Ok(Ref::Local(index as Ix))
    }

    fn refine(&mut self, base: Ref, condition: Condition) -> Result<Ref> {
        let test = self.conditions.len() as Ix;
        self.conditions.push(condition);
        self.push(TypeNode::Refine { base, test })
    }

    fn write(&mut self, dtype: &Type) -> Result<Ref> {
        let id = dtype.identity();
        if let Some(reference) = self.imports.get(&id).or_else(|| self.known.get(&id)) {
            return Ok(*reference);
        }
        let reference = match dtype {
            Type::Absent => self.push(TypeNode::Absent)?,
            Type::Base(base) => self.push(TypeNode::Base(base.clone()))?,
            Type::OpaqueSubset(subset) => {
                let parent = self.write(&subset.parent)?;
                self.push(TypeNode::Subset {
                    declaration: subset.declaration.clone(),
                    parent,
                    family: subset.family.clone(),
                })?
            }
            Type::Set(set) => match set.as_ref() {
                SetNode::Refinement { parent, predicate } => {
                    let parent = self.write(parent)?;
                    self.refine(parent, Condition::Builtin(*predicate))?
                }
                node => {
                    let node = node.clone().try_map_refs(|child| self.write(&child))?;
                    self.push(TypeNode::Set(node))?
                }
            },
        };
        self.known.insert(id, reference);
        Ok(reference)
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

impl Signature {
    /// A matching bound can share an input part. For a direct selection,
    /// refer to its actual input even when another input has the same bound.
    pub(crate) fn write<'a>(
        dtype: &StaticType,
        inputs: impl Iterator<Item = Option<&'a StaticType>>,
        filter: Option<Filter>,
    ) -> Result<Self> {
        let mut writer = Writer::default();
        for (slot, input) in inputs.enumerate() {
            let Some(input) = input else { continue };
            let slot = Ix::try_from(slot).map_err(|_| broken("too many input slots"))?;
            for (part, dtype) in Part::all(input) {
                let reference = Ref::PartOf { slot, part };
                if filter.is_some_and(|f| f.input == slot) && part == Part::Elements {
                    writer.imports.insert(dtype.identity(), reference);
                } else if !matches!(dtype, Type::Absent | Type::Base(BaseIdentity::Builtin(_))) {
                    writer.imports.entry(dtype.identity()).or_insert(reference);
                }
            }
        }
        let mut shape = writer.shape(dtype)?;
        if let Some(filter) = filter {
            let Shape::Set(base) = shape else {
                return Err(broken("filter result is not a set"));
            };
            shape = Shape::Set(writer.refine(base, Condition::IsTrue(filter.predicate))?);
        }
        Ok(Self {
            shape,
            types: writer.types,
            conditions: writer.conditions,
        })
    }

    /// The result is a static bound and, for a direct filter, the slot of
    /// its own predicate. Imported parts are already bound in the input cell:
    /// their exact sources stay attached to that cell.
    pub(crate) fn read<'a>(
        self,
        input: impl Fn(Ix) -> Option<&'a StaticType>,
    ) -> Result<(StaticType, Option<Ix>)> {
        if self.types.len() > MAX_TYPE_NODES || self.conditions.len() > self.types.len() {
            return Err(broken("too many nodes"));
        }
        let mut used = vec![false; self.types.len()];
        let mut tested = vec![false; self.conditions.len()];
        let mut types = Vec::with_capacity(self.types.len());
        let mut predicate = None;
        let resolve = |reference: Ref, types: &[Type], used: &mut [bool]| -> Result<Type> {
            match reference {
                Ref::PartOf { slot, part } => input(slot)
                    .and_then(|dtype| part.of(dtype))
                    .cloned()
                    .ok_or_else(|| broken(format_args!("input {slot} has no {part:?}"))),
                Ref::Local(index) => {
                    let dtype = types.get(index as usize).ok_or_else(|| {
                        broken(format_args!("missing or forward reference {index}"))
                    })?;
                    used[index as usize] = true;
                    Ok(dtype.clone())
                }
            }
        };
        for node in self.types {
            let mut child = |reference| resolve(reference, &types, &mut used);
            let dtype = match node {
                TypeNode::Absent => Type::Absent,
                TypeNode::Base(base) => Type::Base(base),
                TypeNode::Subset {
                    declaration,
                    parent,
                    family,
                } => {
                    let parent = child(parent)?;
                    match family {
                        Some(family) => Type::family_member(family, declaration, parent),
                        None => Type::subset(declaration, parent),
                    }
                }
                TypeNode::Set(SetNode::Refinement { .. }) => {
                    return Err(broken("inline refinement condition"));
                }
                TypeNode::Set(node) => node.try_map_refs(child)?.into(),
                TypeNode::Refine { base, test } => {
                    let base = child(base)?;
                    let condition = self
                        .conditions
                        .get(test as usize)
                        .ok_or_else(|| broken("missing local condition"))?;
                    tested[test as usize] = true;
                    match condition {
                        Condition::Builtin(test) => Type::refined(base, *test),
                        Condition::IsTrue(slot) => {
                            if !matches!(self.shape, Shape::Set(Ref::Local(root)) if root as usize == types.len())
                                || !matches!(input(*slot), Some(StaticType::Metric(_)))
                            {
                                return Err(broken("a filter must read a metric at the set root"));
                            }
                            predicate = Some(*slot);
                            base
                        }
                    }
                }
            };
            if dtype.tree_size() > MAX_TYPE_NODES {
                return Err(broken("expanded type is too large"));
            }
            types.push(dtype);
        }
        let dtype = Self::shape(self.shape, &mut |reference| {
            resolve(reference, &types, &mut used)
        })?;
        if used.iter().chain(&tested).any(|used| !used) {
            return Err(broken("unreachable type or condition"));
        }
        if dtype.tree_size() > MAX_TYPE_NODES {
            return Err(broken("expanded signature is too large"));
        }
        Ok((dtype, predicate))
    }

    fn shape(shape: Shape, root: &mut impl FnMut(Ref) -> Result<Type>) -> Result<StaticType> {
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
                    .map(|(name, member)| Ok((name, Self::shape(member, root)?)))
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
        Signature::write(dtype, inputs.iter().map(Option::as_ref), None).unwrap()
    }
    fn read(signature: Signature, inputs: &[Option<StaticType>]) -> Result<StaticType> {
        signature
            .read(|slot| inputs.get(slot as usize)?.as_ref())
            .map(|r| r.0)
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
        assert!(imported.types.is_empty());
        assert_eq!(
            imported.shape,
            Shape::Set(Ref::PartOf {
                slot: 1,
                part: Part::Elements
            })
        );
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
            published.shape,
            Shape::Metric(
                Ref::PartOf {
                    slot: 0,
                    part: Part::Elements
                },
                Ref::PartOf {
                    slot: 1,
                    part: Part::Result
                },
            )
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
    fn a_filter_reads_its_own_condition_and_imports_the_selected_input() -> Result<()> {
        let set = StaticType::Set(named("User"));
        let predicate = StaticType::Metric(MetricType {
            domain: named("User"),
            result: Type::builtin(BuiltinKind::Bool),
        });
        let inputs = [
            Some(set.clone()),
            Some(predicate.clone()),
            Some(set.clone()),
        ];
        let row = Signature::write(
            &set,
            inputs.iter().map(Option::as_ref),
            Some(Filter {
                input: 2,
                predicate: 1,
            }),
        )?;
        assert_eq!(row.conditions, [Condition::IsTrue(1)]);
        assert_eq!(
            row.types,
            [TypeNode::Refine {
                base: Ref::PartOf {
                    slot: 2,
                    part: Part::Elements
                },
                test: 0,
            }]
        );
        let (bound, condition) = row
            .clone()
            .read(|slot| inputs.get(slot as usize)?.as_ref())?;
        assert_eq!(condition, Some(1));
        assert_eq!(bound.identity(), set.identity());
        // A consumer has no slot 1. Its import never evaluates the
        // predicate in the consumer's frame.
        let consumer = write(&set, &[Some(bound)]);
        assert!(consumer.conditions.is_empty());
        assert_eq!(
            read(consumer, &[Some(set.clone())])?.identity(),
            set.identity()
        );
        assert!(read(row.clone(), &[None, Some(set.clone()), Some(set)]).is_err());
        let mut bad = row.clone();
        bad.conditions.clear();
        assert!(read(bad, &inputs).is_err());
        let mut bad = row.clone();
        bad.conditions.push(Condition::IsTrue(1));
        assert!(read(bad, &inputs).is_err());
        let mut bad = row;
        bad.conditions[0] = Condition::IsTrue(99);
        assert!(read(bad, &inputs).is_err());
        Ok(())
    }

    #[test]
    fn builtin_refinements_are_local_and_topological() -> Result<()> {
        let integer = Type::refined(
            Type::builtin(BuiltinKind::Number),
            crate::sets::Predicate::Integer,
        );
        let set = StaticType::Set(integer);
        let row = write(&set, &[]);
        assert_eq!(
            row.conditions,
            [Condition::Builtin(crate::sets::Predicate::Integer)]
        );
        assert_eq!(read(row, &[])?.identity(), set.identity());
        Ok(())
    }

    #[test]
    fn broken_rows_are_rejected() {
        let set = Some(StaticType::Set(named("Item")));
        let row = |types: Vec<TypeNode>, root| Signature {
            shape: Shape::Set(Ref::Local(root)),
            types,
            conditions: vec![],
        };
        let imported = |slot, part| Signature {
            shape: Shape::Set(Ref::PartOf { slot, part }),
            types: vec![],
            conditions: vec![],
        };
        let union = |parts| TypeNode::Set(SetNode::Union { parts });
        for (case, signature) in [
            ("no such slot", imported(5, Part::Elements)),
            ("a name slot", imported(1, Part::Elements)),
            ("another part", imported(0, Part::Result)),
            ("no root", row(vec![TypeNode::Absent], 1)),
            ("a self reference", row(vec![union(vec![Ref::Local(0)])], 0)),
            (
                "a cycle",
                row(
                    vec![union(vec![Ref::Local(1)]), union(vec![Ref::Local(0)])],
                    1,
                ),
            ),
            (
                "an unreachable node",
                row(vec![TypeNode::Absent, TypeNode::Absent], 1),
            ),
        ] {
            assert!(read(signature, &[set.clone(), None]).is_err(), "{case}");
        }
        // 2^17 leaves in 18 nodes: the size is checked before use.
        let mut types = vec![TypeNode::Absent];
        for index in 0..17 {
            let field = |name: &str| crate::sets::Component {
                name: name.into(),
                dtype: Ref::Local(index),
            };
            types.push(TypeNode::Set(SetNode::Product {
                fields: vec![field("1"), field("2")],
            }));
        }
        assert!(read(row(types, 17), &[]).is_err());
    }
}
