use super::literals::Literals;
use super::{BaseIdentity, BuiltinKind, Node, Type};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, OnceLock, Weak},
};

/// Content identity of a type node. Only the immediate child identities
/// participate in construction. The wire format still describes the type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct TypeId([u8; 32]);

impl Serialize for TypeId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl TypeId {
    pub(crate) fn of(value: &impl Serialize) -> Self {
        crate::interrupt::count_type_identity();
        let bytes = crate::storage::canonical_key(value).expect("type identity is encodable");
        Self(Sha256::digest(bytes).into())
    }

    pub(crate) fn tagged(tag: &'static [u8], children: &[Self]) -> Self {
        crate::interrupt::count_type_identity();
        let mut digest = Sha256::new();
        digest.update(tag);
        digest.update([0]);
        for child in children {
            digest.update(child.0);
        }
        Self(digest.finalize().into())
    }

    pub(crate) fn metric(domain: Self, result: Self) -> Self {
        INTERNER.with(|entries| {
            let mut entries = entries.borrow_mut();
            let key = (domain, result);
            if let Some(id) = entries.metrics.get(&key) {
                return *id;
            }
            let id = Self::tagged(b"metric", &[domain, result]);
            if entries.metrics.len() < COMMON_IDENTITIES {
                entries.metrics.insert(key, id);
            }
            id
        })
    }

    pub(super) fn base(base: &BaseIdentity) -> Self {
        match base {
            BaseIdentity::Builtin(kind) => {
                const BUILTINS: usize = BuiltinKind::Record as usize + 1;
                static IDS: [OnceLock<TypeId>; BUILTINS] = [const { OnceLock::new() }; BUILTINS];
                *IDS[kind.clone() as usize].get_or_init(|| Self::of(&("base", base)))
            }
            BaseIdentity::Declared(key) => INTERNER.with(|entries| {
                let mut entries = entries.borrow_mut();
                if let Some(id) = entries
                    .bases
                    .get(&key.namespace)
                    .and_then(|names| names.get(&key.name))
                {
                    return *id;
                }
                let id = Self::of(&("base", base));
                if entries.base_count < COMMON_IDENTITIES {
                    entries.base_count += 1;
                    entries
                        .bases
                        .entry(key.namespace.clone())
                        .or_default()
                        .insert(key.name.clone(), id);
                }
                id
            }),
        }
    }

    pub(crate) fn hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut output = String::with_capacity(64);
        for byte in self.0 {
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 15) as usize] as char);
        }
        output
    }

    pub(super) fn bit(self, bit: usize) -> bool {
        self.0[bit / 8] & (0x80 >> (bit % 8)) != 0
    }

    pub(super) fn common_prefix(self, other: Self) -> usize {
        self.0
            .iter()
            .zip(other.0)
            .enumerate()
            .find_map(|(index, (a, b))| {
                (a != &b).then(|| index * 8 + (a ^ b).leading_zeros() as usize)
            })
            .unwrap_or(256)
    }
}

/// An interned set node and the size of its expanded type, capped at the
/// result-type limit. Both are derived when the node is first constructed.
#[derive(Clone, Debug)]
pub(crate) struct InternedSet(Arc<Set>);

#[derive(Debug)]
struct Set {
    id: TypeId,
    size: usize,
    empty: OnceLock<bool>,
    recipe: Recipe,
}

#[derive(Debug)]
enum Recipe {
    Node(Node<Type>),
    Positioned {
        product: Node<Type>,
        packed: Node<Type>,
    },
    Exclusion {
        base: Type,
        literals: Literals,
        materialized: OnceLock<Node<Type>>,
    },
}

#[derive(Default)]
struct Interner {
    sets: HashMap<TypeId, Weak<Set>>,
    until_sweep: usize,
    bases: HashMap<String, HashMap<String, TypeId>>,
    base_count: usize,
    metrics: HashMap<(TypeId, TypeId), TypeId>,
}

const COMMON_IDENTITIES: usize = 8192;

thread_local! {
    static INTERNER: RefCell<Interner> = RefCell::new(Interner::default());
}

impl InternedSet {
    pub(super) fn new(node: Node<Type>) -> Self {
        if let Node::Intersection { parts } = &node {
            if let Some((base, literals)) = Type::literal_exclusions(parts) {
                return Self::excluding(base, literals);
            }
        }
        let mut size = 1usize;
        let fingerprint = node
            .clone()
            .try_map_refs(|child| {
                size = size.saturating_add(child.tree_size());
                Ok(child.identity())
            })
            .expect("mapping type identities is infallible");
        Self::intern(TypeId::of(&("set", fingerprint)), size, Recipe::Node(node))
    }

    pub(super) fn excluding(base: Type, literals: Literals) -> Self {
        let size = 1 + base.tree_size() + literals.exclusion_size();
        let id = TypeId::of(&("exclude", base.identity(), literals.identity()));
        Self::intern(
            id,
            size,
            Recipe::Exclusion {
                base,
                literals,
                materialized: OnceLock::new(),
            },
        )
    }

    pub(super) fn positioned(left: Type, right: Type, fields: Vec<crate::sets::Component<Type>>) -> Self {
        let size = fields.iter().fold(1usize, |size, field| {
            size.saturating_add(field.dtype.tree_size())
        });
        let roles = fields.iter().map(|field| (&field.name, field.dtype.identity())).collect::<Vec<_>>();
        let id = TypeId::of(&("product roles", roles));
        Self::intern(id, size, Recipe::Positioned {
            product: Node::Product { left: left.clone(), right: right.clone(), fields },
            packed: Node::Product { left, right, fields: Vec::new() },
        })
    }

    pub(super) fn positions(&self) -> Option<&[crate::sets::Component<Type>]> {
        if let Recipe::Positioned { product: Node::Product { fields, .. }, .. } = &self.0.recipe {
            Some(fields)
        } else {
            None
        }
    }

    pub(super) fn packed_node(&self) -> &Node<Type> {
        match &self.0.recipe {
            Recipe::Positioned { packed, .. } => packed,
            _ => self.as_ref(),
        }
    }

    fn intern(id: TypeId, size: usize, recipe: Recipe) -> Self {
        INTERNER.with(|entries| {
            let mut entries = entries.borrow_mut();
            if let Some(set) = entries.sets.get(&id).and_then(Weak::upgrade) {
                return Self(set);
            }
            if entries.until_sweep == 0 {
                entries.sets.retain(|_, entry| entry.strong_count() != 0);
                entries.until_sweep = entries.sets.len().max(1024);
            }
            entries.until_sweep -= 1;
            let set = Arc::new(Set {
                id,
                size: size.min(super::super::values::MAX_TYPE_NODES + 1),
                empty: OnceLock::new(),
                recipe,
            });
            entries.sets.insert(id, Arc::downgrade(&set));
            Self(set)
        })
    }

    pub(super) fn id(&self) -> TypeId {
        self.0.id
    }

    pub(super) fn tree_size(&self) -> usize {
        self.0.size
    }

    pub(super) fn known_empty(
        &self,
        prove: impl FnOnce() -> super::Result<bool>,
    ) -> super::Result<bool> {
        if let Some(empty) = self.0.empty.get() {
            crate::interrupt::check()?;
            return Ok(*empty);
        }
        let empty = prove()?;
        let _ = self.0.empty.set(empty);
        Ok(empty)
    }

    pub(super) fn exclusions(&self) -> Option<(&Type, &Literals)> {
        match &self.0.recipe {
            Recipe::Exclusion { base, literals, .. } => Some((base, literals)),
            _ => None,
        }
    }
}

impl AsRef<Node<Type>> for InternedSet {
    fn as_ref(&self) -> &Node<Type> {
        match &self.0.recipe {
            Recipe::Node(node) => node,
            Recipe::Positioned { product, .. } => product,
            Recipe::Exclusion {
                base,
                literals,
                materialized,
            } => materialized.get_or_init(|| {
                let mut parts = vec![base.clone()];
                literals.visit(&mut parts);
                Node::Intersection { parts }
            }),
        }
    }
}

impl Serialize for InternedSet {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for InternedSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Node::deserialize(deserializer).map(Self::new)
    }
}
