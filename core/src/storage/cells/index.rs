//! Immutable indexes over the name rows of a revision.
use super::*;
use crate::semantic_plan::identity::NominalDeclKey;
use im::{OrdMap, OrdSet};

type Root = Option<NominalDeclKey>;
type NameRow = (Option<Name>, Root, bool, Option<RecoverySelector>);
type Buckets = OrdMap<Root, OrdSet<NameKey>>;
pub(super) type RecoverySelector = (String, bool);

#[derive(Clone, Default)]
pub(crate) struct RevisionIndex {
    pub(super) names: NameIndex,
    pub(in crate::storage) sdk_types: crate::temporal::Types,
}

#[derive(Clone, Default)]
pub(super) struct NameIndex {
    // Keep B-tree nodes small: rebalancing moves entire nodes on the stack.
    rows: OrdMap<NameKey, Arc<NameRow>>,
    prefixes: OrdMap<Vec<u8>, Buckets>,
    members: OrdMap<NameNamespace, Buckets>,
    recoveries: OrdMap<RecoverySelector, OrdSet<NameKey>>,
}

impl NameIndex {
    // Declarations are searched by target, including declarations whose
    // proofs failed. Keep the durable address independent of this index.
    fn index_prefix(key: &NameKey) -> Vec<u8> {
        match key {
            NameKey::Project(ProjectName::Recovery { .. }) => vec![7],
            NameKey::Project(ProjectName::Parked { key, .. }) if key.registered_publication() => {
                key.competing_claims()
            }
            _ => key.ordered_prefix(),
        }
    }

    pub(super) fn get(&self, key: &NameKey) -> Option<&Option<Name>> {
        self.rows.get(key).map(|row| &row.0)
    }

    pub(super) fn set(
        &mut self,
        key: NameKey,
        name: Option<Name>,
        root: Root,
        visible_member: bool,
        recovery: Option<RecoverySelector>,
    ) {
        let previous = self.rows.insert(
            key.clone(),
            Arc::new((name, root.clone(), visible_member, recovery.clone())),
        );
        let previous = previous.as_deref();
        if let Some((_, _, _, Some(selector))) = previous {
            self.remove_recovery(selector, &key);
        }
        if let Some(selector) = &recovery {
            self.recoveries
                .entry(selector.clone())
                .or_default()
                .insert(key.clone());
        }
        let buckets = self.prefixes.entry(Self::index_prefix(&key)).or_default();
        if let Some((_, previous, _, _)) = previous {
            Self::remove_from(buckets, previous, &key);
        }
        buckets.entry(root.clone()).or_default().insert(key.clone());
        if let Some(namespace) = Self::namespace(&key) {
            if let Some((_, previous, true, _)) = previous {
                let buckets = self.members.get_mut(namespace).expect("indexed namespace");
                Self::remove_from(buckets, previous, &key);
                if buckets.is_empty() {
                    self.members.remove(namespace);
                }
            }
            if visible_member {
                self.members
                    .entry(namespace.clone())
                    .or_default()
                    .entry(root)
                    .or_default()
                    .insert(key);
            }
        }
    }

    fn namespace(key: &NameKey) -> Option<&NameNamespace> {
        match key {
            NameKey::Metric { namespace, .. }
            | NameKey::Object { namespace, .. }
            | NameKey::Include { namespace, .. } => Some(namespace),
            _ => None,
        }
    }

    fn remove_from(buckets: &mut Buckets, root: &Root, key: &NameKey) {
        let names = buckets.get_mut(root).expect("indexed name bucket");
        names.remove(key);
        if names.is_empty() {
            buckets.remove(root);
        }
    }

    pub(super) fn remove(&mut self, key: &NameKey) {
        if let Some((_, root, visible_member, recovery)) = self.rows.remove(key).as_deref() {
            if let Some(selector) = recovery {
                self.remove_recovery(selector, key);
            }
            let prefix = Self::index_prefix(key);
            let buckets = self.prefixes.get_mut(&prefix).expect("indexed name prefix");
            Self::remove_from(buckets, root, key);
            if buckets.is_empty() {
                self.prefixes.remove(&prefix);
            }
            if let Some(namespace) = Self::namespace(key).filter(|_| *visible_member) {
                let buckets = self.members.get_mut(namespace).expect("indexed namespace");
                Self::remove_from(buckets, root, key);
                if buckets.is_empty() {
                    self.members.remove(namespace);
                }
            }
        }
    }

    fn remove_recovery(&mut self, selector: &RecoverySelector, key: &NameKey) {
        let names = self.recoveries.get_mut(selector).expect("indexed recovery");
        names.remove(key);
        if names.is_empty() {
            self.recoveries.remove(selector);
        }
    }

    pub(super) fn recoveries(&self, selector: &RecoverySelector) -> impl Iterator<Item = &NameKey> {
        self.recoveries
            .get(selector)
            .into_iter()
            .flat_map(OrdSet::iter)
    }

    pub(super) fn binding_inputs<'a>(
        &'a self,
        binding: &'a str,
    ) -> impl Iterator<Item = (&'a str, CellId)> + 'a {
        let first = NameKey::Project(ProjectName::BindingInput {
            binding: binding.into(),
            slot: String::new(),
        });
        self.rows
            .range(first..)
            .map_while(move |(key, row)| match key {
                NameKey::Project(ProjectName::BindingInput {
                    binding: owner,
                    slot,
                }) if owner == binding => Some((slot.as_str(), row.0.as_ref())),
                _ => None,
            })
            .filter_map(|(slot, name)| Some((slot, name?.cell)))
    }

    // The Object range precedes metrics. A saved type graph needs neither
    // metric publications nor declaration metadata outside its component.
    pub(super) fn public_object_cells(&self) -> Vec<(NameKey, CellId)> {
        self.rows
            .range(NameKey::object("", "")..)
            .take_while(|(key, _)| matches!(key, NameKey::Object { .. }))
            .filter(|(key, _)| key.public_export())
            .filter_map(|(key, row)| Some((key.clone(), row.0.as_ref()?.cell)))
            .collect()
    }

    pub(super) fn buckets(&self, prefix: &[u8]) -> Option<&Buckets> {
        self.prefixes.get(prefix)
    }

    pub(super) fn with_prefix<'a>(
        &'a self,
        prefix: &'a [u8],
    ) -> impl Iterator<Item = (&'a NameKey, &'a Option<Name>)> + 'a {
        self.prefixes
            .range::<_, [u8]>((
                std::ops::Bound::Included(prefix),
                std::ops::Bound::Unbounded,
            ))
            .take_while(move |(ordered, _)| ordered.starts_with(prefix))
            .flat_map(|(_, buckets)| buckets.values().flat_map(OrdSet::iter))
            .map(|key| (key, &self.rows[key].0))
    }

    pub(super) fn rooted<'a>(
        &'a self,
        prefix: &[u8],
        roots: &[NominalDeclKey],
    ) -> impl Iterator<Item = (&'a NameKey, &'a Option<Name>)> + 'a {
        self.rooted_rows(self.prefixes.get(prefix), roots)
    }

    pub(super) fn members<'a>(
        &'a self,
        namespace: &NameNamespace,
        roots: &[NominalDeclKey],
    ) -> impl Iterator<Item = (&'a NameKey, &'a Option<Name>)> + 'a {
        self.rooted_rows(self.members.get(namespace), roots)
    }

    pub(super) fn has_other_roots(&self, prefix: &[u8], roots: &[NominalDeclKey]) -> bool {
        self.prefixes.get(prefix).is_some_and(|bucket| {
            bucket.len()
                > usize::from(bucket.contains_key(&None))
                    + roots
                        .iter()
                        .filter(|root| bucket.contains_key(&Some((*root).clone())))
                        .count()
        })
    }

    fn rooted_rows<'a>(
        &'a self,
        buckets: Option<&'a Buckets>,
        roots: &[NominalDeclKey],
    ) -> impl Iterator<Item = (&'a NameKey, &'a Option<Name>)> + 'a {
        std::iter::once(None)
            .chain(roots.iter().cloned().map(Some))
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(move |root| buckets?.get(&root))
            .flat_map(OrdSet::iter)
            .map(|key| (key, &self.rows[key].0))
    }
}
