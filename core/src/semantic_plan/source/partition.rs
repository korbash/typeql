//! A proof of disjointness belongs to the whole partition. Each branch
//! remembers the index of the member it selected, including nested unions.
use super::{CellId, ResolvedSource, Result};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, serde::Serialize)]
pub(crate) struct Partition {
    identity: CellId,
    #[serde(skip)]
    members: Arc<HashMap<String, Option<usize>>>,
    #[serde(skip)]
    parents: Arc<HashMap<String, Range<usize>>>,
}

impl PartialEq for Partition {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}
impl Eq for Partition {}
impl std::hash::Hash for Partition {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.identity.hash(state)
    }
}

impl Partition {
    /// Include the direct members and optionally their flattened alternatives.
    /// A physical partition only proves exclusion of the direct populations.
    pub(crate) fn new<'a>(
        sources: impl Iterator<Item = &'a ResolvedSource>,
        nested: bool,
    ) -> Result<Self> {
        Self::with_parents(sources, nested, Vec::new())
    }

    /// The leaves of a nested disjoint union are contiguous in declaration
    /// order, including when a stored subtree is one indivisible member.
    pub(crate) fn with_parents<'a>(
        sources: impl Iterator<Item = &'a ResolvedSource>,
        nested: bool,
        parents: Vec<(String, Range<usize>)>,
    ) -> Result<Self> {
        let mut members = HashMap::new();
        let mut order = Vec::new();
        for (index, source) in sources.enumerate() {
            let children = nested
                .then(|| source.union_members())
                .flatten()
                .into_iter()
                .flatten();
            for member in std::iter::once(source).chain(children) {
                crate::interrupt::check()?;
                order.push((index, member.id()));
                // A member repeated across disjoint branches must be empty.
                let at = members
                    .entry(member.address().to_owned())
                    .or_insert(Some(index));
                if *at != Some(index) {
                    *at = None;
                }
            }
        }
        let identity = CellId::digest(&crate::canonical::key(&(&order, &parents))?);
        Ok(Self {
            identity,
            members: Arc::new(members),
            parents: Arc::new(parents.into_iter().collect()),
        })
    }

    pub(crate) fn has_parents(&self) -> bool {
        !self.parents.is_empty()
    }

    pub(crate) fn included_parent(&self, selected: usize, key: &str) -> bool {
        self.parents
            .get(key)
            .is_some_and(|range| range.contains(&selected))
    }

    pub(crate) fn excludes(&self, selected: usize, key: &str) -> bool {
        self.parents
            .get(key)
            .is_some_and(|range| !range.contains(&selected))
            || self
                .members
                .get(key)
                .is_some_and(|index| *index != Some(selected))
    }
}

#[test]
fn nested_partitions_distinguish_which_children_were_excluded() -> Result<()> {
    use super::Kind;
    let a = ResolvedSource::new(Kind::Read("a".into()))?;
    let b = ResolvedSource::new(Kind::Read("b".into()))?;
    let c = ResolvedSource::new(Kind::Read("c".into()))?;
    let ab = ResolvedSource::union_of([&a, &b].into_iter())?;
    let bc = ResolvedSource::union_of([&b, &c].into_iter())?;
    let left = Partition::new([&ab, &c].into_iter(), true)?;
    let right = Partition::new([&a, &bc].into_iter(), true)?;
    assert!(!left.excludes(0, b.address()));
    assert!(left.excludes(1, ab.address()));
    assert!(left.excludes(1, b.address()));
    assert!(right.excludes(0, b.address()));
    assert_ne!(left.identity, right.identity);
    let physical = Partition::new([&ab, &c].into_iter(), false)?;
    assert!(physical.excludes(1, ab.address()));
    assert!(!physical.excludes(1, b.address()));
    Ok(())
}
