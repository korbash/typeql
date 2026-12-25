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

const ADDRESS_PREFIX: &str = "owned:";

mod order;
mod partition;
pub(crate) use partition::Partition;
mod parts;
use parts::Parts;

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSource(Arc<Recipe>);
#[derive(Debug)]
struct Recipe {
    address: CellId,
    text: OnceLock<String>,
    order: OnceLock<order::Key>,
    canonical: OnceLock<ResolvedSource>,
    empty: OnceLock<bool>,
    execution_local: OnceLock<bool>,
    dynamic: [OnceLock<bool>; 2],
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
pub(crate) enum Kind {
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
    /// `values` is a set that contains every key. Like the proof of a filter,
    /// it follows from the key and is not part of the address.
    Image {
        input: ResolvedSource,
        key: Expr,
        values: Option<ResolvedSource>,
    },
    Group {
        input: ResolvedSource,
        key: Option<Expr>,
        values: Option<ResolvedSource>,
    },
}
impl ResolvedSource {
    pub(crate) fn new(kind: Kind) -> Result<Self> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SourceRecipes);
        if matches!(kind, Kind::Group { .. }) { crate::interrupt::count_work(crate::interrupt::WorkKind::GroupRecipes); }
        let bytes = match &kind {
            Kind::Unit => crate::canonical::key(&("unit",))?,
            Kind::Read(binding) => crate::canonical::key(&("read", binding))?,
            Kind::Input(id) => crate::canonical::key(&("input", id))?,
            Kind::Nominal(domain) => crate::canonical::key(&("nominal", domain.identity()))?,
            Kind::Union(parts) => crate::canonical::key(&("union", parts.id()))?,
            Kind::Product { parts, roles } => {
                let members = parts.iter().map(|(part, count)| (part.id(), *count)).collect::<Vec<_>>();
                crate::canonical::key(&("product", members, roles))?
            }
            Kind::Filter {
                input, predicate, ..
            } => crate::canonical::key(&("filter", input.address(), predicate))?,
            Kind::Image { input, key, .. } => {
                crate::canonical::key(&("image", input.address(), key))?
            }
            Kind::Group { input, key, .. } => {
                crate::canonical::key(&("group", input.address(), key))?
            }
        };
        let filter_root = match &kind {
            Kind::Filter { input, .. } => Some(input.unfiltered().clone()),
            _ => None,
        };
        Ok(Self(Arc::new(Recipe {
            address: CellId::digest(&bytes),
            text: OnceLock::new(),
            order: OnceLock::new(),
            canonical: OnceLock::new(),
            empty: OnceLock::new(),
            execution_local: OnceLock::new(),
            dynamic: Default::default(),
            filter_root,
            kind,
        })))
    }

    pub(crate) fn address(&self) -> &str {
        self.0.text.get_or_init(|| format!("{ADDRESS_PREFIX}{}", self.0.address))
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

    pub(crate) fn kind(&self) -> &Kind {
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

    pub(crate) fn alternatives(&self) -> impl Iterator<Item = &Self> {
        let (single, parts) = match self.kind() {
            Kind::Union(parts) => (None, Some(parts)),
            _ => (Some(self), None),
        };
        single.into_iter().chain(parts.into_iter().flat_map(Parts::iter))
    }

    pub(crate) fn unfiltered(&self) -> &Self {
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
    /// only where there is an actual tie to break. In particular
    /// a bound null value wins over an unbound member just like any other fact.
    pub(crate) fn first_bound_member<'a, 's, T>(
        &'s self,
        bindings: impl Iterator<Item = (&'a str, T)>,
        mut lookup: impl FnMut(&str) -> Option<T>,
    ) -> Result<Option<T>> {
        let Kind::Union(parts) = self.kind() else { return Ok(None) };
        let mut winner: Option<(&Self, T)> = None;
        let mut consider = |member: &'s Self, bound: T| -> Result<()> {
            if let Some((best, _)) = &winner {
                if best.order_key()? <= member.order_key()? {
                    return Ok(());
                }
            }
            winner = Some((member, bound));
            Ok(())
        };
        // A wide union typically holds one or two of the current bindings.
        // On a deeply filtered row the union can be the smaller side.
        if parts.len() <= bindings.size_hint().0 {
            for member in parts.iter() {
                crate::interrupt::check()?;
                if let Some(bound) = lookup(member.address()) {
                    consider(member, bound)?;
                }
            }
        } else {
            for (address, bound) in bindings {
                crate::interrupt::check()?;
                let Some(id) = address.strip_prefix(ADDRESS_PREFIX).and_then(|hex| hex.parse().ok()) else {
                    continue;
                };
                if let Some(member) = parts.get(id).filter(|member| member.address() == address) {
                    consider(member, bound)?;
                }
            }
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

    pub(crate) fn dynamic(&self, include_groups: bool) -> bool {
        *self.0.dynamic[usize::from(include_groups)].get_or_init(|| match self.kind() {
            Kind::Read(_) | Kind::Filter { .. } | Kind::Image { .. } => true,
            Kind::Group { .. } => include_groups,
            Kind::Union(parts) => parts.dynamic(include_groups),
            Kind::Product { parts, .. } => parts.iter().any(|(part, _)| part.dynamic(include_groups)),
            _ => false,
        })
    }

    pub(crate) fn observed_key(&self) -> Option<(&Self, &Expr)> {
        match self.kind() {
            Kind::Image { input, key, .. } | Kind::Group { input, key: Some(key), .. } => Some((input, key)),
            _ => None,
        }
    }

    /// The set that contains every observed key, where one is known.
    pub(super) fn key_values(&self) -> Option<&Self> {
        match self.kind() {
            Kind::Image { values, .. } | Kind::Group { values, .. } => values.as_ref(),
            _ => None,
        }
    }

    /// The set that contains one role of every tuple of this source.
    pub(super) fn role(&self, name: &str) -> Option<Self> {
        let mut source = self.unfiltered();
        while let Some(values) = source.key_values() {
            source = values.unfiltered();
        }
        let Kind::Product { parts, roles } = source.kind() else {
            return None;
        };
        // A positional factor of several roles is itself a product.
        let mut index = roles.iter().position(|role| role == name)?;
        for (part, width) in parts {
            if index < *width {
                return if *width == 1 { Some(part.clone()) } else { part.role(&(index + 1).to_string()) };
            }
            index -= width;
        }
        None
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
                values: None,
            },
            Source::Group { input, group_key } => Kind::Group {
                input: Self::build(input, resolve)?,
                key: group_key.clone(),
                values: None,
            },
        };
        Self::new(kind)
    }

    pub(crate) fn union_of<'a>(members: impl Iterator<Item = &'a Self>) -> Result<Self> {
        let mut parts = Parts::default();
        for member in members {
            parts = parts.merge(&Parts::from_source(member.clone()))?;
        }
        Self::union(parts)
    }

    pub(crate) fn filtered(&self, predicate: Expr) -> Result<Self> {
        Self::new(Kind::Filter { input: self.clone(), predicate, proof: None })
    }
}

struct Resolver<'a> {
    fetch: &'a mut dyn ReadCells,
    active: BTreeSet<CellId>,
}

impl Resolver<'_> {
    fn walk(&mut self, source: &Source, formula: &CellFormula) -> Result<ResolvedSource> {
        // Resolve wide formulas without scanning the input list once per member.
        let wide = matches!(source, Source::Union(_) | Source::Product { .. });
        let allowed = (wide && formula.inputs.len() > 8).then(|| {
            formula.inputs.iter().filter_map(|input| match input {
                CellInput::Cell(id) => Some(*id),
                _ => None,
            }).collect::<std::collections::HashSet<_>>()
        });
        ResolvedSource::build(source, &mut |id| {
            let present = match &allowed {
                Some(ids) => ids.contains(id),
                None => formula.inputs.iter().any(|input| matches!(input, CellInput::Cell(cell) if cell == id)),
            };
            if !present {
                return Err(crate::CoreError::Internal("source reference outside formula inputs".into()));
            }
            let cell = self.fetch.source_cell(id)?;
            if let Some(resolved) = cell.source.get() {
                crate::interrupt::charge(0)?;
                return Ok(resolved.clone());
            }
            crate::interrupt::check()?;
            if !self.active.insert(*id) {
                return Err(crate::CoreError::Internal("cycle in immutable source inputs".into()));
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
