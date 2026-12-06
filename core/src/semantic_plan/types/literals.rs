//! A persistent set of literal exclusions. A compressed binary trie hashes
//! the same set to the same address for every insertion order, and appending
//! a branch changes only the path to its literal.
use super::{Type, TypeId};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) enum Literals {
    One(Type),
    More(Arc<Branch>),
}

#[derive(Debug)]
pub(super) struct Branch {
    bit: usize,
    first: TypeId,
    left: Literals,
    right: Literals,
    id: TypeId,
    size: usize,
}

impl Literals {
    pub(super) fn identity(&self) -> TypeId {
        match self {
            Self::One(literal) => literal.identity(),
            Self::More(branch) => branch.id,
        }
    }

    fn first(&self) -> TypeId {
        match self {
            Self::One(literal) => literal.identity(),
            Self::More(branch) => branch.first,
        }
    }

    pub(super) fn exclusion_size(&self) -> usize {
        match self {
            Self::One(literal) => 1 + literal.tree_size(),
            Self::More(branch) => branch.size,
        }
    }

    fn branch(bit: usize, left: Self, right: Self) -> Self {
        Self::More(Arc::new(Branch {
            bit,
            first: left.first(),
            id: TypeId::of(&("excluded literals", bit, left.identity(), right.identity())),
            size: left.exclusion_size().saturating_add(right.exclusion_size()),
            left,
            right,
        }))
    }

    pub(super) fn with(&self, literal: Type) -> Self {
        self.merge(&Self::One(literal))
    }

    fn split_bit(&self) -> usize {
        match self {
            Self::One(_) => 256,
            Self::More(branch) => branch.bit,
        }
    }

    pub(super) fn merge(&self, other: &Self) -> Self {
        if self.identity() == other.identity() {
            return self.clone();
        }
        let bit = self.first().common_prefix(other.first());
        let left_bit = self.split_bit();
        let right_bit = other.split_bit();
        if bit < left_bit.min(right_bit) {
            return if self.first().bit(bit) {
                Self::branch(bit, other.clone(), self.clone())
            } else {
                Self::branch(bit, self.clone(), other.clone())
            };
        }
        match (self, other) {
            (Self::More(left), Self::More(right)) if left_bit == right_bit => {
                Self::branch(left_bit, left.left.merge(&right.left), left.right.merge(&right.right))
            }
            (Self::More(left), _) if left_bit < right_bit => {
                let (a, b) = if other.first().bit(left_bit) {
                    (left.left.clone(), left.right.merge(other))
                } else {
                    (left.left.merge(other), left.right.clone())
                };
                Self::branch(left_bit, a, b)
            }
            _ => other.merge(self),
        }
    }

    pub(super) fn contains(&self, id: TypeId) -> bool {
        let mut node = self;
        loop {
            match node {
                Self::One(literal) => return literal.identity() == id,
                Self::More(branch) => {
                    node = if id.bit(branch.bit) {
                        &branch.right
                    } else {
                        &branch.left
                    };
                }
            }
        }
    }

    pub(super) fn contains_all(&self, other: &Self) -> bool {
        if self.identity() == other.identity() {
            return true;
        }
        match (self, other) {
            (_, Self::One(literal)) => self.contains(literal.identity()),
            (Self::More(left), Self::More(right)) if left.bit == right.bit => {
                left.left.contains_all(&right.left) && left.right.contains_all(&right.right)
            }
            (Self::More(left), Self::More(right)) if left.bit < right.bit => {
                let branch = if right.first.bit(left.bit) {
                    &left.right
                } else {
                    &left.left
                };
                branch.contains_all(other)
            }
            _ => false,
        }
    }

    pub(super) fn visit(&self, out: &mut Vec<Type>) {
        match self {
            Self::One(literal) => out.push(literal.negate()),
            Self::More(branch) => {
                branch.left.visit(out);
                branch.right.visit(out);
            }
        }
    }
}
