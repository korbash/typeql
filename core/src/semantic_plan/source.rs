//! The result of resolving immutable source inputs. Recipes share their input
//! values, and their address is built from input addresses rather than by
//! repeatedly expanding every prefix into a serialized tree.
use super::{
    values::{SetPlan, Source, Value},
    Expr, Type,
};
use crate::storage::{CellFormula, CellId, CellInput, ReadCells};
use std::{collections::BTreeSet, sync::Arc};
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSource(Arc<Recipe>);
#[derive(Debug)]
struct Recipe {
    address: String,
    kind: Kind,
}
#[derive(Debug)]
enum Kind {
    Unit,
    Read(String),
    Input(CellId),
    Nominal(Type),
    Union(Vec<ResolvedSource>),
    Product {
        left: ResolvedSource,
        right: ResolvedSource,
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
    fn new(kind: Kind) -> Result<Self> {
        use sha2::{Digest, Sha256};
        let bytes = match &kind {
            Kind::Unit => crate::storage::canonical_key(&("unit",))?,
            Kind::Read(binding) => crate::storage::canonical_key(&("read", binding))?,
            Kind::Input(id) => crate::storage::canonical_key(&("input", id))?,
            Kind::Nominal(domain) => crate::storage::canonical_key(&("nominal", domain))?,
            Kind::Union(parts) => crate::storage::canonical_key(&(
                "union",
                parts.iter().map(Self::address).collect::<Vec<_>>(),
            ))?,
            Kind::Product { left, right, roles } => {
                crate::storage::canonical_key(&("product", left.address(), right.address(), roles))?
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
        let address = format!("owned:{:x}", Sha256::digest(bytes));
        Ok(Self(Arc::new(Recipe { address, kind })))
    }
    pub(crate) fn address(&self) -> &str {
        &self.0.address
    }
    pub(crate) fn owned_address(source: &Source) -> Result<String> {
        Ok(Self::build(source, &mut |id| Self::new(Kind::Input(*id)))?
            .address()
            .to_owned())
    }
    fn build(source: &Source, resolve: &mut dyn FnMut(&CellId) -> Result<Self>) -> Result<Self> {
        crate::interrupt::check()?;
        let kind = match source {
            Source::Unit => Kind::Unit,
            Source::Read { binding } => Kind::Read(binding.clone()),
            Source::Input(id) => return resolve(id),
            Source::Nominal { domain } => Kind::Nominal(domain.clone()),
            Source::Union(parts) => {
                let mut flattened = Vec::new();
                for part in parts {
                    let part = Self::build(part, resolve)?;
                    if let Kind::Union(parts) = &part.0.kind {
                        flattened.extend(parts.iter().cloned());
                    } else {
                        flattened.push(part);
                    }
                }
                flattened.sort_by(|a, b| a.address().cmp(b.address()));
                flattened.dedup_by(|a, b| a.address() == b.address());
                if flattened.len() == 1 {
                    return Ok(flattened.pop().unwrap());
                }
                Kind::Union(flattened)
            }
            Source::Product { left, right, roles } => Kind::Product {
                left: Self::build(left, resolve)?,
                right: Self::build(right, resolve)?,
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
    /// Existing semantic readers ask for a tree. Address readers never expand it.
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
                    .map(|p| {
                        let source = p.expanded()?;
                        Ok((crate::storage::canonical_key(&source)?, source))
                    })
                    .collect::<Result<Vec<_>>>()?;
                keyed.sort_by(|a, b| a.0.cmp(&b.0));
                Source::Union(keyed.into_iter().map(|(_, source)| source).collect())
            }
            Kind::Product { left, right, roles } => Source::Product {
                left: Box::new(left.expanded()?),
                right: Box::new(right.expanded()?),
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

pub(crate) fn resolve(
    source: &Source,
    formula: &CellFormula,
    mut fetch: impl ReadCells,
) -> Result<ResolvedSource> {
    fn walk(
        source: &Source,
        formula: &CellFormula,
        fetch: &mut dyn ReadCells,
        active: &mut BTreeSet<CellId>,
    ) -> Result<ResolvedSource> {
        ResolvedSource::build(source, &mut |id| {
            if !formula
                .inputs
                .iter()
                .any(|input| matches!(input, CellInput::Cell(input) if input == id))
            {
                return Err("source reference outside formula inputs".into());
            }
            let cell = fetch.cell(id)?;
            if let Some(resolved) = cell.source.get() {
                return Ok(resolved.clone());
            }
            if !active.insert(*id) {
                return Err("cycle in immutable source inputs".into());
            }
            cell.result.validate_inputs(&cell.formula)?;
            let source = match &cell.result.value {
                Value::Metric(metric) => metric.source.clone(),
                Value::Set {
                    source: Some(source),
                    ..
                } => source.clone(),
                Value::Set {
                    plan: SetPlan::Static(domain),
                    source: None,
                } => Source::Nominal {
                    domain: domain.clone(),
                },
                _ => return Err("input has no logical source".into()),
            };
            let resolved = walk(&source, &cell.formula, fetch, active)?;
            active.remove(id);
            let _ = cell.source.set(resolved.clone());
            Ok(resolved)
        })
    }
    walk(source, formula, &mut fetch, &mut BTreeSet::new())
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
            left: Box::new(a.clone()),
            right: Box::new(b.clone()),
            roles,
        };
        assert_ne!(
            ResolvedSource::owned_address(&product(vec!["a".into(), "b".into()])).unwrap(),
            ResolvedSource::owned_address(&product(vec!["b".into(), "a".into()])).unwrap()
        );
    }
}
