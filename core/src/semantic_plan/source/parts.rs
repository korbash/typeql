//! A persistent set of union parts, addressed by the contents of its trie.
use super::{Kind, ResolvedSource, Result};
use crate::storage::CellId;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug, Default)]
pub(crate) struct Parts(Option<Arc<Node>>);

#[derive(Debug)]
struct Node {
    first: CellId,
    leaves: usize,
    id: CellId,
    dynamic: [bool; 2],
    kind: Part,
    normalized: OnceLock<Parts>,
}

#[derive(Debug)]
enum Part {
    Leaf(ResolvedSource),
    Split {
        bit: usize,
        left: Parts,
        right: Parts,
    },
}

impl Parts {
    pub(super) fn from_source(source: ResolvedSource) -> Self {
        if let Kind::Union(parts) = source.kind() {
            return parts.clone();
        }
        let id = source.id();
        Self(Some(Arc::new(Node {
            first: id,
            leaves: 1,
            id,
            dynamic: [source.dynamic(false), source.dynamic(true)],
            kind: Part::Leaf(source),
            normalized: OnceLock::new(),
        })))
    }

    pub(super) fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |node| node.leaves)
    }

    pub(super) fn id(&self) -> Option<CellId> {
        self.0.as_ref().map(|node| node.id)
    }

    pub(super) fn dynamic(&self, include_groups: bool) -> bool {
        self.0
            .as_ref()
            .is_some_and(|node| node.dynamic[usize::from(include_groups)])
    }

    pub(super) fn single(&self) -> Option<&ResolvedSource> {
        match &self.0.as_ref()?.kind {
            Part::Leaf(source) => Some(source),
            Part::Split { .. } => None,
        }
    }

    pub(in crate::semantic_plan) fn contains(&self, id: CellId) -> bool {
        self.get(id).is_some()
    }

    pub(super) fn get(&self, id: CellId) -> Option<&ResolvedSource> {
        let mut current = self;
        while let Some(node) = &current.0 {
            match &node.kind {
                Part::Leaf(source) => return (source.id() == id).then_some(source),
                Part::Split { bit, left, right } => {
                    current = if id.bit(*bit) { right } else { left };
                }
            }
        }
        None
    }

    fn split(bit: usize, left: Self, right: Self) -> Result<Self> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SourceRecipes);
        let first = left.0.as_ref().expect("nonempty part subtree").first;
        let id = CellId::digest(&crate::canonical::key(&(
            "union parts",
            bit,
            left.id(),
            right.id(),
        ))?);
        Ok(Self(Some(Arc::new(Node {
            first,
            leaves: left.len() + right.len(),
            id,
            dynamic: [false, true].map(|groups| left.dynamic(groups) || right.dynamic(groups)),
            kind: Part::Split { bit, left, right },
            normalized: OnceLock::new(),
        }))))
    }

    pub(super) fn merge(&self, other: &Self) -> Result<Self> {
        let Some(a) = &self.0 else {
            return Ok(other.clone());
        };
        let Some(b) = &other.0 else {
            return Ok(self.clone());
        };
        if a.id == b.id {
            return Ok(self.clone());
        }
        let bit = a.first.common_prefix(b.first);
        let a_bit = a.bit();
        let b_bit = b.bit();
        if bit < a_bit.min(b_bit) {
            return if a.first.bit(bit) {
                Self::split(bit, other.clone(), self.clone())
            } else {
                Self::split(bit, self.clone(), other.clone())
            };
        }
        match (&a.kind, &b.kind) {
            (
                Part::Split { bit, left, right },
                Part::Split {
                    left: l, right: r, ..
                },
            ) if a_bit == b_bit => Self::split(*bit, left.merge(l)?, right.merge(r)?),
            (Part::Split { bit, left, right }, _) if a_bit < b_bit => {
                if b.first.bit(*bit) {
                    Self::split(*bit, left.clone(), right.merge(other)?)
                } else {
                    Self::split(*bit, left.merge(other)?, right.clone())
                }
            }
            _ => other.merge(self),
        }
    }

    pub(in crate::semantic_plan) fn iter(&self) -> impl Iterator<Item = &ResolvedSource> {
        let mut pending = self.0.as_deref().into_iter().collect::<Vec<_>>();
        std::iter::from_fn(move || {
            while let Some(node) = pending.pop() {
                match &node.kind {
                    Part::Leaf(source) => return Some(source),
                    Part::Split { left, right, .. } => {
                        pending.extend(right.0.as_deref());
                        pending.extend(left.0.as_deref());
                    }
                }
            }
            None
        })
    }

    pub(in crate::semantic_plan) fn normalize(
        &self,
        map: &mut impl FnMut(&ResolvedSource) -> Result<ResolvedSource>,
    ) -> Result<Self> {
        let Some(node) = &self.0 else {
            return Ok(self.clone());
        };
        if let Some(result) = node.normalized.get() {
            return Ok(result.clone());
        }
        let result = match &node.kind {
            Part::Leaf(source) => Self::from_source(map(source)?),
            Part::Split { left, right, .. } => {
                left.normalize(map)?.merge(&right.normalize(map)?)?
            }
        };
        let _ = node.normalized.set(result.clone());
        Ok(result)
    }
}

impl Node {
    fn bit(&self) -> usize {
        match &self.kind {
            Part::Leaf(_) => 256,
            Part::Split { bit, .. } => *bit,
        }
    }
}
