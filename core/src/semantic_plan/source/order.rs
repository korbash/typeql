//! The canonical order of union members is observable when more than one
//! member supplies a binding (including a bound NULL). Compare the same
//! components in the same order as the named Source encoding, but share
//! child keys, and skip equal subgraphs by address.
use super::{CellId, Kind, ResolvedSource, Result};
use crate::canonical::key as canonical_key;
use std::{cmp::Ordering, sync::Arc};

// Named externally tagged variants compare by encoded name (length, then
// bytes). Unit is encoded as a string after the single-entry maps. Arrays
// compare by length first. Keep this contract covered by the oracle below.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Read(Vec<u8>),
    Group(Key, Vec<u8>),
    Image(Key, Vec<u8>),
    Input(Vec<u8>),
    Union(usize, Vec<Key>),
    Filter(Key, Vec<u8>),
    Nominal(Vec<u8>),
    Product(usize, Vec<(Key, usize)>, Vec<u8>),
    Unit,
}

#[derive(Clone, Debug)]
pub(super) struct Key(CellId, Arc<Node>);

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Key {}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        if self == other {
            Ordering::Equal
        } else {
            self.1.cmp(&other.1)
        }
    }
}

impl ResolvedSource {
    pub(super) fn order_key(&self) -> Result<Key> {
        // A shared filter input can have a long spine. Compute its keys
        // inside out, stopping at an already ordered prefix.
        let mut current = self;
        let mut steps = Vec::new();
        while let Some((input, predicate)) = current.filter() {
            if current.0.order.get().is_some() {
                break;
            }
            crate::interrupt::check()?;
            steps.push((current, predicate));
            current = input;
        }
        let mut key = current.node_order_key()?;
        for (source, predicate) in steps.into_iter().rev() {
            let node = Node::Filter(key, canonical_key(predicate)?);
            key = Key(source.id(), Arc::new(node));
            let _ = source.0.order.set(key.clone());
        }
        Ok(key)
    }

    fn node_order_key(&self) -> Result<Key> {
        if let Some(key) = self.0.order.get() {
            return Ok(key.clone());
        }
        crate::interrupt::check()?;
        let node = match self.kind() {
            Kind::Read(binding) => Node::Read(canonical_key(binding)?),
            Kind::Group { input, key, .. } => Node::Group(input.order_key()?, canonical_key(key)?),
            Kind::Image { input, key, .. } => Node::Image(input.order_key()?, canonical_key(key)?),
            Kind::Input(id) => Node::Input(canonical_key(id)?),
            Kind::Union(parts) => {
                let mut keys = parts
                    .iter()
                    .map(Self::order_key)
                    .collect::<Result<Vec<_>>>()?;
                keys.sort_unstable();
                Node::Union(keys.len(), keys)
            }
            Kind::Filter { .. } => unreachable!("uncached filters handled by order_key"),
            Kind::Nominal(domain) => Node::Nominal(canonical_key(domain)?),
            Kind::Product { parts, roles } => {
                let keys = parts
                    .iter()
                    .map(|(child, count)| Ok((child.order_key()?, *count)))
                    .collect::<Result<Vec<_>>>()?;
                Node::Product(keys.len(), keys, canonical_key(roles)?)
            }
            Kind::Unit => Node::Unit,
        };
        let key = Key(self.id(), Arc::new(node));
        let _ = self.0.order.set(key.clone());
        Ok(key)
    }

    pub(crate) fn ordered_alternatives(&self) -> Result<Vec<&Self>> {
        let Some(members) = self.union_members() else {
            return Ok(vec![self]);
        };
        let mut keyed = members
            .map(|member| Ok((member.order_key()?, member)))
            .collect::<Result<Vec<_>>>()?;
        keyed.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(keyed.into_iter().map(|(_, member)| member).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::identity::BuiltinKind;
    use crate::semantic_plan::{values::Source, Expr, Type};

    #[test]
    fn member_order_matches_canonical_source_bytes() -> Result<()> {
        let read = |s: &str| Source::Read { binding: s.into() };
        let input = Expr::Input(CellId::digest(b"key"));
        let product = |name: &str| Source::Product {
            parts: vec![(read("inner"), 1)],
            roles: vec![name.into()],
        };
        let mut cases = vec![
            Source::Unit,
            read("aa"),
            read("b"),
            Source::Input(CellId::digest(b"x")),
            Source::Nominal {
                domain: Type::builtin(BuiltinKind::Number),
            },
            Source::Nominal {
                domain: Type::builtin(BuiltinKind::String),
            },
            Source::Union(vec![read("b"), read("aa")]),
            Source::Filter {
                input: Box::new(read("a")),
                predicate: input.clone(),
                proof: None,
            },
            Source::Filter {
                input: Box::new(read("b")),
                predicate: input.clone(),
                proof: None,
            },
            Source::Image {
                input: Box::new(read("a")),
                key: input.clone(),
            },
            Source::Group {
                input: Box::new(read("a")),
                group_key: Some(input),
            },
            Source::Group {
                input: Box::new(read("a")),
                group_key: None,
            },
            product("a"),
            product("b"),
            product("aa"),
        ];
        cases.sort_by_cached_key(|source| canonical_key(source).unwrap());
        let keys = cases
            .iter()
            .map(|source| ResolvedSource::owned(source)?.order_key())
            .collect::<Result<Vec<_>>>()?;
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]), "{keys:?}");
        Ok(())
    }

    #[test]
    fn sparse_bindings_do_not_walk_the_whole_union_or_prioritize_nonnull() -> Result<()> {
        for width in [16, 64, 256] {
            let parts = (0..width)
                .map(|i| ResolvedSource::new(Kind::Read(format!("table{i:03}"))))
                .collect::<Result<Vec<_>>>()?;
            let union = ResolvedSource::union_of(parts.iter())?;
            let first = (parts[0].address(), None);
            let last = (parts[width - 1].address(), Some(42));
            for bindings in [[last, first], [first, last]] {
                let (selected, visits) = crate::interrupt::measured_work(|| {
                    union
                        .first_bound_member(bindings.into_iter(), |_| unreachable!())
                        .unwrap()
                });
                assert_eq!(selected, Some(None));
                assert!(visits <= 4, "width={width} visits={visits}");
            }
        }
        Ok(())
    }

    #[test]
    fn small_union_does_not_scan_a_long_binding_chain() -> Result<()> {
        let first = ResolvedSource::new(Kind::Read("a".into()))?;
        let last = ResolvedSource::new(Kind::Read("z".into()))?;
        let union = ResolvedSource::union_of([&first, &last].into_iter())?;
        let mut calls = 0;
        let bindings = (0..256).map(|_| -> (&str, Option<i32>) { panic!("scanned row bindings") });
        let winner = union.first_bound_member(bindings, |key| {
            calls += 1;
            Some((key == last.address()).then_some(42))
        })?;
        assert_eq!(calls, 2);
        assert_eq!(winner, Some(None));
        Ok(())
    }

    #[test]
    fn shared_products_visit_nodes_once_despite_exponential_tree_size() -> Result<()> {
        for depth in [8, 16, 32, 64] {
            let mut shared = ResolvedSource::new(Kind::Unit)?;
            for _ in 0..depth {
                shared = ResolvedSource::new(Kind::Product {
                    parts: vec![(shared.clone(), 1), (shared, 1)],
                    roles: vec!["a".into(), "b".into()],
                })?;
            }
            let (_, work) = crate::interrupt::measured_work(|| shared.order_key().unwrap());
            assert_eq!(work, depth + 1);
            let (_, cached) = crate::interrupt::measured_work(|| shared.order_key().unwrap());
            assert_eq!(cached, 0);
        }
        Ok(())
    }
}
