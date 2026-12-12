//! The result of resolving immutable source inputs. Recipes share their input
//! values, and their address is built from input addresses rather than by
//! repeatedly expanding every prefix into a serialized tree.
use super::{
    values::{ResolvedSourceKey, SetPlan, Source, Value},
    Expr, Type,
};
use crate::storage::{CellFormula, CellId, CellInput, GraphCell, ReadCells};
use std::{collections::BTreeSet, sync::{Arc, OnceLock}};
type Result<T> = std::result::Result<T, crate::CoreError>;

mod parts;
use parts::Parts;

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSource(Arc<Recipe>);
#[derive(Debug)]
struct Recipe {
    address: CellId,
    text: OnceLock<String>,
    canonical: OnceLock<ResolvedSource>,
    empty: OnceLock<bool>,
    execution_local: OnceLock<bool>,
    filter_root: Option<ResolvedSource>,
    kind: Kind,
}
impl serde::Serialize for ResolvedSource {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        // A branch assumption fingerprints the recipe without encoding its tree.
        self.id().serialize(serializer)
    }
}

#[derive(Debug)]
pub(super) enum Kind {
    Unit,
    Read(String),
    Input(CellId),
    Nominal(Type),
    Union(Parts),
    Product {
        parts: Vec<(ResolvedSource, usize)>,
        roles: Vec<String>,
    },
    Filter {
        input: ResolvedSource,
        predicate: Expr,
        proof: Option<Arc<super::evaluation::FilterBound>>,
    },
    Image {
        input: ResolvedSource,
        key: Expr,
    },
    Group {
        input: ResolvedSource,
        key: Option<Expr>,
    },
}
impl ResolvedSource {
    pub(super) fn new(kind: Kind) -> Result<Self> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SourceRecipes);
        if matches!(kind, Kind::Group { .. }) { crate::interrupt::count_work(crate::interrupt::WorkKind::GroupRecipes); }
        let bytes = match &kind {
            Kind::Unit => crate::storage::canonical_key(&("unit",))?,
            Kind::Read(binding) => crate::storage::canonical_key(&("read", binding))?,
            Kind::Input(id) => crate::storage::canonical_key(&("input", id))?,
            Kind::Nominal(domain) => crate::storage::canonical_key(&("nominal", domain.identity()))?,
            Kind::Union(parts) => crate::storage::canonical_key(&("union", parts.id()))?,
            Kind::Product { parts, roles } => {
                let members = parts.iter().map(|(part, count)| (part.id(), *count)).collect::<Vec<_>>();
                crate::storage::canonical_key(&("product", members, roles))?
            }
            Kind::Filter {
                input, predicate, ..
            } => crate::storage::canonical_key(&("filter", input.address(), predicate))?,
            Kind::Image { input, key } => {
                crate::storage::canonical_key(&("image", input.address(), key))?
            }
            Kind::Group { input, key } => {
                crate::storage::canonical_key(&("group", input.address(), key))?
            }
        };
        let filter_root = match &kind {
            Kind::Filter { input, .. } => Some(input.unfiltered().clone()),
            _ => None,
        };
        Ok(Self(Arc::new(Recipe {
            address: CellId::digest(&bytes),
            text: OnceLock::new(),
            canonical: OnceLock::new(),
            empty: OnceLock::new(),
            execution_local: OnceLock::new(),
            filter_root,
            kind,
        })))
    }

    pub(crate) fn address(&self) -> &str {
        self.0.text.get_or_init(|| format!("owned:{}", self.0.address))
    }

    pub(crate) fn id(&self) -> CellId {
        self.0.address
    }

    pub(super) fn comparison_key(&self) -> ResolvedSourceKey {
        ResolvedSourceKey {
            address: self.id(),
            unit: matches!(self.kind(), Kind::Unit),
        }
    }

    pub(super) fn unit_key() -> ResolvedSourceKey {
        static KEY: OnceLock<ResolvedSourceKey> = OnceLock::new();
        KEY.get_or_init(|| Self::new(Kind::Unit).expect("unit source is encodable").comparison_key())
            .clone()
    }

    pub(super) fn kind(&self) -> &Kind {
        &self.0.kind
    }

    pub(super) fn nominal(dtype: Type) -> Self {
        Self::new(Kind::Nominal(dtype)).expect("nominal source identity is encodable")
    }

    pub(super) fn known_empty(&self, prove: impl FnOnce() -> Result<bool>) -> Result<bool> {
        if let Some(empty) = self.0.empty.get() {
            return Ok(*empty);
        }
        let empty = prove()?;
        let _ = self.0.empty.set(empty);
        Ok(empty)
    }

    pub(super) fn normalize(&self, build: impl FnOnce() -> Result<Self>) -> Result<Self> {
        if let Some(result) = self.0.canonical.get() {
            return Ok(result.clone());
        }
        let result = build()?;
        if !Arc::ptr_eq(&self.0, &result.0) {
            let _ = self.0.canonical.set(result.clone());
        }
        Ok(result)
    }

    pub(super) fn union(parts: Parts) -> Result<Self> {
        if let Some(part) = parts.single() {
            return Ok(part.clone());
        }
        Self::new(Kind::Union(parts))
    }

    pub(super) fn alternatives(&self) -> impl Iterator<Item = &Self> {
        let (single, parts) = match self.kind() {
            Kind::Union(parts) => (None, Some(parts)),
            _ => (Some(self), None),
        };
        single.into_iter().chain(parts.into_iter().flat_map(Parts::iter))
    }

    pub(super) fn unfiltered(&self) -> &Self {
        self.0.filter_root.as_ref().unwrap_or(self)
    }

    /// Only for binding a table: the read below filters has its own address.
    pub(crate) fn terminal_read(&self) -> Option<(&str, &str)> {
        let root = self.unfiltered();
        match root.kind() {
            Kind::Read(binding) => Some((binding, root.address())),
            _ => None,
        }
    }

    pub(crate) fn nominal_domain(&self) -> Option<&Type> {
        match self.kind() {
            Kind::Nominal(domain) => Some(domain),
            _ => None,
        }
    }

    pub(crate) fn union_members(&self) -> Option<impl Iterator<Item = &Self>> {
        match self.kind() {
            Kind::Union(parts) => Some(parts.iter()),
            _ => None,
        }
    }

    /// A union may have several bound members. Preserve the canonical order
    /// of expanded() only where there is an actual tie to break. In particular
    /// a bound null value wins over an unbound member just like any other fact.
    pub(crate) fn first_bound_member<T>(
        &self,
        mut lookup: impl FnMut(&str) -> Option<T>,
    ) -> Result<Option<T>> {
        let Some(members) = self.union_members() else { return Ok(None) };
        let mut winner: Option<(&Self, T)> = None;
        let mut key = None;
        for member in members {
            crate::interrupt::check()?;
            let Some(bound) = lookup(member.address()) else { continue };
            if let Some((best, _)) = &winner {
                if key.is_none() {
                    key = Some(best.expanded_with_key()?.0);
                }
                let candidate = member.expanded_with_key()?.0;
                if key.as_ref().is_some_and(|best| *best <= candidate) {
                    continue;
                }
                key = Some(candidate);
            }
            winner = Some((member, bound));
        }
        Ok(winner.map(|(_, bound)| bound))
    }

    pub(crate) fn filter(&self) -> Option<(&Self, &Expr)> {
        match self.kind() {
            Kind::Filter { input, predicate, .. } => Some((input, predicate)),
            _ => None,
        }
    }

    /// A declaration of a filtered subset, possibly extended with Null.
    pub(crate) fn nullable_filter_predicate(&self) -> Result<Option<&Expr>> {
        let null = Type::builtin(super::identity::BuiltinKind::Null);
        let mut predicate = None;
        for member in self.alternatives() {
            crate::interrupt::check()?;
            if let Some(domain) = member.nominal_domain() {
                if domain.subtype(&null)? { continue; }
            }
            let Some((_, test)) = member.filter() else { return Ok(None) };
            if predicate.replace(test).is_some() { return Ok(None); }
        }
        Ok(predicate)
    }

    pub(crate) fn is_image(&self) -> bool {
        matches!(self.kind(), Kind::Image { .. })
    }

    pub(crate) fn product_parts(&self) -> Option<&[(Self, usize)]> {
        match self.kind() {
            Kind::Product { parts, .. } => Some(parts),
            _ => None,
        }
    }

    pub(crate) fn is_unit(&self) -> bool {
        matches!(self.kind(), Kind::Unit)
    }

    pub(crate) fn is_group(&self) -> bool {
        matches!(self.kind(), Kind::Group { .. })
    }

    /// Exact ancestry through filters only. A proof of set inclusion would
    /// also admit unrelated populations and cannot identify the same read.
    pub(crate) fn filters_from(&self, ancestor: &Self) -> Result<bool> {
        let mut current = self;
        while current.id() != ancestor.id() {
            let Kind::Filter { input, .. } = current.kind() else {
                return Ok(false);
            };
            crate::interrupt::check()?;
            current = input;
        }
        Ok(true)
    }

    /// Terminal read rows have an execution-local separator, not public facts.
    pub(crate) fn execution_local_identity(&self) -> bool {
        *self.0.execution_local.get_or_init(|| match self.kind() {
            Kind::Read(_) => true,
            Kind::Filter { input, .. } => input.execution_local_identity(),
            Kind::Union(parts) => parts.iter().any(Self::execution_local_identity),
            Kind::Product { parts, .. } => parts.iter().any(|(part, _)| part.execution_local_identity()),
            _ => false,
        })
    }

    pub(super) fn dynamic(&self, include_groups: bool) -> bool {
        match self.kind() {
            Kind::Read(_) | Kind::Filter { .. } | Kind::Image { .. } => true,
            Kind::Group { .. } => include_groups,
            Kind::Union(parts) => parts.dynamic(include_groups),
            Kind::Product { parts, .. } => parts.iter().any(|(part, _)| part.dynamic(include_groups)),
            _ => false,
        }
    }

    pub(crate) fn observed_key(&self) -> Option<(&Self, &Expr)> {
        match self.kind() {
            Kind::Image { input, key } | Kind::Group { input, key: Some(key) } => Some((input, key)),
            _ => None,
        }
    }

    pub(super) fn covers(&self, receiver: &Self) -> Result<bool> {
        super::domains::covers(self, receiver, None)
    }

    pub(crate) fn owned_address(source: &Source) -> Result<String> {
        Ok(Self::owned(source)?
            .address()
            .to_owned())
    }

    pub(super) fn owned(source: &Source) -> Result<Self> {
        Self::build(source, &mut |id| {
            crate::interrupt::check()?;
            Self::new(Kind::Input(*id))
        })
    }
    fn build(source: &Source, resolve: &mut dyn FnMut(&CellId) -> Result<Self>) -> Result<Self> {
        if let Source::Input(id) = source {
            return resolve(id);
        }
        crate::interrupt::check()?;
        let kind = match source {
            Source::Unit => Kind::Unit,
            Source::Read { binding } => Kind::Read(binding.clone()),
            Source::Input(_) => unreachable!("input sources are resolved above"),
            Source::Nominal { domain } => Kind::Nominal(domain.clone()),
            Source::Union(parts) => {
                let mut flattened = Parts::default();
                for part in parts {
                    let part = Parts::from_source(Self::build(part, resolve)?);
                    flattened = flattened.merge(&part)?;
                }
                return Self::union(flattened);
            }
            Source::Product { parts, roles } => Kind::Product {
                parts: parts.iter().map(|(part, count)| Ok((Self::build(part, resolve)?, *count)))
                    .collect::<Result<_>>()?,
                roles: roles.clone(),
            },
            Source::Filter {
                input,
                predicate,
                proof,
            } => Kind::Filter {
                input: Self::build(input, resolve)?,
                predicate: predicate.clone(),
                proof: proof.clone(),
            },
            Source::Image { input, key } => Kind::Image {
                input: Self::build(input, resolve)?,
                key: key.clone(),
            },
            Source::Group { input, group_key } => Kind::Group {
                input: Self::build(input, resolve)?,
                key: group_key.clone(),
            },
        };
        Self::new(kind)
    }
    fn expanded_with_key(&self) -> Result<(Vec<u8>, Source)> {
        let source = self.expanded()?;
        Ok((crate::storage::canonical_key(&source)?, source))
    }

    /// Compatibility with planner entry points that still take an owned source tree.
    pub(crate) fn expanded(&self) -> Result<Source> {
        Ok(match &self.0.kind {
            Kind::Unit => Source::Unit,
            Kind::Read(binding) => Source::Read {
                binding: binding.clone(),
            },
            Kind::Input(id) => Source::Input(*id),
            Kind::Nominal(domain) => Source::Nominal {
                domain: domain.clone(),
            },
            Kind::Union(parts) => {
                // Keep the established canonical order seen by semantic proofs.
                let mut keyed = parts
                    .iter()
                    .map(Self::expanded_with_key)
                    .collect::<Result<Vec<_>>>()?;
                keyed.sort_by(|a, b| a.0.cmp(&b.0));
                Source::Union(keyed.into_iter().map(|(_, source)| source).collect())
            }
            Kind::Product { parts, roles } => Source::Product {
                parts: parts.iter().map(|(part, count)| Ok((part.expanded()?, *count)))
                    .collect::<Result<_>>()?,
                roles: roles.clone(),
            },
            Kind::Filter {
                input,
                predicate,
                proof,
            } => Source::Filter {
                input: Box::new(input.expanded()?),
                predicate: predicate.clone(),
                proof: proof.clone(),
            },
            Kind::Image { input, key } => Source::Image {
                input: Box::new(input.expanded()?),
                key: key.clone(),
            },
            Kind::Group { input, key } => Source::Group {
                input: Box::new(input.expanded()?),
                group_key: key.clone(),
            },
        })
    }
}

struct Resolver<'a> {
    fetch: &'a mut dyn ReadCells,
    active: BTreeSet<CellId>,
}

impl Resolver<'_> {
    fn walk(&mut self, source: &Source, formula: &CellFormula) -> Result<ResolvedSource> {
        ResolvedSource::build(source, &mut |id| {
            if !formula
                .inputs
                .iter()
                .any(|input| matches!(input, CellInput::Cell(input) if input == id))
            {
                return Err("source reference outside formula inputs".into());
            }
            let cell = self.fetch.source_cell(id)?;
            if let Some(resolved) = cell.source.get() {
                crate::interrupt::charge(0)?;
                return Ok(resolved.clone());
            }
            crate::interrupt::check()?;
            if !self.active.insert(*id) {
                return Err("cycle in immutable source inputs".into());
            }
            let resolved = self.cell(&cell)?.ok_or("input has no logical source")?;
            self.active.remove(id);
            Ok(resolved)
        })
    }

    fn cell(&mut self, cell: &GraphCell) -> Result<Option<ResolvedSource>> {
        if let Some(resolved) = cell.source.get() {
            return Ok(Some(resolved.clone()));
        }
        let resolved = match &cell.result.value {
            Value::Metric(metric) => self.walk(&metric.source, &cell.formula)?,
            Value::Set { source: Some(source), .. } => self.walk(source, &cell.formula)?,
            Value::Set { plan: SetPlan::Static(domain), source: None } => {
                ResolvedSource::new(Kind::Nominal(domain.clone()))?
            }
            _ => return Ok(None),
        };
        let _ = cell.source.set(resolved.clone());
        Ok(Some(resolved))
    }
}

pub(crate) fn resolve(
    source: &Source,
    formula: &CellFormula,
    mut fetch: impl ReadCells,
) -> Result<ResolvedSource> {
    Resolver { fetch: &mut fetch, active: BTreeSet::new() }.walk(source, formula)
}

pub(crate) fn cell_source(cell: &GraphCell, fetch: &mut dyn ReadCells) -> Result<Option<ResolvedSource>> {
    crate::interrupt::charge(0)?;
    Resolver { fetch, active: BTreeSet::new() }.cell(cell)
}

pub(crate) fn for_cell(id: &CellId, fetch: &mut dyn ReadCells) -> Result<ResolvedSource> {
    let cell = fetch.source_cell(id)?;
    cell_source(&cell, fetch)?.ok_or_else(|| "cell has no logical source".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chain(n: usize) -> Source {
        let mut source = Source::Unit;
        for i in 0..n {
            source = Source::Filter {
                input: Box::new(source),
                predicate: Expr::Input(CellId::digest(i.to_string().as_bytes())),
                proof: None,
            };
        }
        source
    }
    #[test]
    fn a_population_address_visits_each_recipe_node_once() {
        for n in [100, 300, 500] {
            let source = chain(n);
            let (address, work) =
                crate::interrupt::measured_work(|| ResolvedSource::owned_address(&source).unwrap());
            assert_eq!(work, n + 1);
            assert_eq!(
                address,
                ResolvedSource::owned_address(&source.clone()).unwrap()
            );
            let other = Source::Filter {
                input: Box::new(source),
                predicate: Expr::Input(CellId::digest(b"different")),
                proof: None,
            };
            assert_ne!(address, ResolvedSource::owned_address(&other).unwrap());
        }
    }

    #[test]
    fn filter_ancestry_and_union_members_keep_their_own_addresses() -> Result<()> {
        let first = ResolvedSource::owned(&chain(1))?;
        let second = ResolvedSource::owned(&chain(2))?;
        let other = ResolvedSource::owned(&Source::Filter {
            input: Box::new(Source::Unit),
            predicate: Expr::Input(CellId::digest(b"unrelated")),
            proof: None,
        })?;
        let union = ResolvedSource::owned(&Source::Union(vec![chain(1), chain(2)]))?;
        assert!(second.filters_from(&first)?);
        assert!(!first.filters_from(&second)?);
        assert!(!second.filters_from(&other)?);
        assert!(!second.filters_from(&union)?);
        let keys = union.union_members().unwrap().map(ResolvedSource::id).collect::<BTreeSet<_>>();
        assert_eq!(keys, BTreeSet::from([first.id(), second.id()]));
        assert!(!keys.contains(&union.id()));
        Ok(())
    }

    #[test]
    fn only_a_single_nonnull_filtered_member_supplies_the_promised_predicate() -> Result<()> {
        let null = Source::Nominal { domain: Type::builtin(super::super::identity::BuiltinKind::Null) };
        let single = ResolvedSource::owned(&Source::Union(vec![chain(2), null.clone()]))?;
        let Expr::Input(predicate) = single.nullable_filter_predicate()?.unwrap() else {
            panic!("expected the outer filter");
        };
        assert_eq!(*predicate, CellId::digest(b"1"));
        for other in [chain(1), Source::Unit] {
            let mixed = ResolvedSource::owned(&Source::Union(vec![chain(2), other, null.clone()]))?;
            assert!(mixed.nullable_filter_predicate()?.is_none());
        }
        Ok(())
    }

    #[test]
    fn source_addresses_keep_union_normalization_and_product_roles() {
        let a = Source::Read {
            binding: "a".into(),
        };
        let b = Source::Read {
            binding: "b".into(),
        };
        let first = Source::Union(vec![a.clone(), b.clone()]);
        let second = Source::Union(vec![b.clone(), Source::Union(vec![a.clone(), b.clone()])]);
        assert_eq!(
            ResolvedSource::owned_address(&first).unwrap(),
            ResolvedSource::owned_address(&second).unwrap()
        );
        let product = |roles| Source::Product {
            parts: vec![(a.clone(), 1), (b.clone(), 1)],
            roles,
        };
        assert_ne!(
            ResolvedSource::owned_address(&product(vec!["a".into(), "b".into()])).unwrap(),
            ResolvedSource::owned_address(&product(vec!["b".into(), "a".into()])).unwrap()
        );
    }
}
