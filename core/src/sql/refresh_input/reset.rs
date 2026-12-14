//! Keep the previous generation solely as evidence for snapshot transitions.
//! Unmatched new properties have no old observation to compare, even NULL.
use super::{col, typed_null, Changes, Definition, JoinKey, Mutation, Result, Sql, P};
use std::collections::BTreeMap;
use typeql_protocol::refresh::{Address, FactKeyRole, FixedFactRole, KeyLiteral};

/// A logical component that is not physically present on both sides.
/// Project both values under the same internal name so the two left
/// joins (replacement and omission) compare the complete tuple.
struct KeyProjection {
    name: String,
    carrier: P,
    before: Sql,
    after: Sql,
}

fn carrier(role: &FixedFactRole) -> Result<P> {
    Ok(match role.ty.as_str() {
        "int" => P::Int,
        "double" => P::Double,
        "decimal" => P::Decimal,
        "text" => P::Text,
        "bool" => P::Bool,
        _ => return Err("unsupported fixed fact key type".into()),
    })
}

fn role_value(role: &FactKeyRole<'_>, ty: P) -> Result<Sql> {
    let fixed = match role {
        FactKeyRole::Column(name) => return Ok(col("r", name, ty)),
        FactKeyRole::Constant(fixed) => fixed,
    };
    Ok(match &fixed.value {
        KeyLiteral::Null => typed_null(ty),
        KeyLiteral::Bool(value) => Sql::bool(*value),
        KeyLiteral::Integer(value) => Sql::int(*value),
        KeyLiteral::Number(value) => {
            let number = value
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or("invalid fixed numeric fact key")?;
            crate::sql::literal(&crate::datum::Datum::Number(number))?
        }
        KeyLiteral::Text(value) => Sql::text(value),
    })
}

pub(super) struct Previous<'a> {
    pub address: &'a Address,
    key: &'a [String],
    /// Current physical name to previous physical name.
    pub columns: BTreeMap<&'a str, &'a str>,
    projected: Vec<KeyProjection>,
}

impl<'a> Previous<'a> {
    pub fn is_key(&self, name: &str) -> bool {
        self.key.iter().any(|k| k == name)
    }

    pub fn baseline(&self) -> impl Iterator<Item = Sql> + '_ {
        self.projected
            .iter()
            .map(|k| k.before.clone().aliased(&k.name))
    }

    pub fn delivery(&self) -> impl Iterator<Item = Sql> + '_ {
        self.projected
            .iter()
            .map(|k| k.after.clone().aliased(&k.name))
    }

    pub fn keys<'s>(&'s self, source: &'s str) -> impl Iterator<Item = JoinKey> + 's {
        self.projected.iter().map(move |k| JoinKey {
            probe: col(source, &k.name, k.carrier),
            column: k.name.clone(),
            null_safe: true,
        })
    }

    pub(super) fn for_reset(
        old: &'a Definition,
        new: &'a Definition,
        rules: &Changes,
    ) -> Result<Option<Self>> {
        let (Some(before), Some(after)) = (&old.fact, &new.fact) else {
            return Ok(None);
        };
        if !new.can_transfer_fact_history(old) {
            return Ok(None);
        }
        // The identity authenticates the ordered typed key independently
        // of column names. The other two roles are explicit in both plans.
        let mut columns = BTreeMap::new();
        let mut projected = Vec::new();
        for (index, (previous, current)) in before.key_roles().zip(after.key_roles()).enumerate() {
            let ty = match (&previous, &current) {
                (FactKeyRole::Column(old), FactKeyRole::Column(new)) => {
                    columns.insert(*new, *old);
                    continue;
                }
                (FactKeyRole::Constant(fixed), _) | (_, FactKeyRole::Constant(fixed)) => {
                    carrier(fixed)?
                }
            };
            projected.push(KeyProjection {
                name: format!("k{index}"),
                carrier: ty,
                before: role_value(&previous, ty)?,
                after: role_value(&current, ty)?,
            });
        }
        for slot in &new.slots {
            let name = &slot.name;
            if after.key.contains(name) {
                continue;
            }
            let role = if name == &after.version {
                Some(&before.version)
            } else if name == &after.ingested_at {
                Some(&before.ingested_at)
            } else {
                None
            };
            let prior = if let Some(role) = role {
                old.slots.iter().find(|s| &s.name == role)
            } else {
                // A physical key can itself store an immutable property.
                // Match it like any other value on the same live fact.
                if matches!(rules.mutable.get(name), Some(Mutation::Any)) {
                    continue;
                }
                // A direct property's fingerprint survives a change of
                // applicability. Other equations need the exact formula.
                let property = after.properties.get(name);
                // A rename and a result type change may coincide. A prior
                // observation under a different reference key still binds
                // the declaration, but its encoded values cannot be compared.
                let declaration = after.declarations.get(name);
                let mut candidates = old.slots.iter().filter(|s| {
                    match (declaration, before.declarations.get(&s.name)) {
                        (Some(current), Some(previous)) => current == previous,
                        _ => {
                            s.formula == slot.formula
                                || property
                                    .is_some_and(|p| before.properties.get(&s.name) == Some(p))
                        }
                    }
                });
                let matched = candidates.next();
                if matched.is_none()
                    && !old.slots.iter().any(|s| &s.name == name)
                    && !declaration.is_some_and(|current| {
                        before
                            .declarations
                            .values()
                            .any(|previous| previous.identity == current.identity)
                    })
                {
                    continue;
                }
                // Multiple exact copies are one observation. Competing
                // formulas for the same property need an explicit boundary.
                matched.filter(|first| candidates.all(|s| old.same_fact_value(first, s)))
            };
            let Some(prior) = prior.filter(|s| s.ty == slot.ty) else {
                return Err(format!(
                    "reset cannot verify transitions for {name} without a unique compatible previous column, mark the replacement snapshot breaking"
                ).into());
            };
            columns.insert(name.as_str(), prior.name.as_str());
        }
        Ok(Some(Self {
            address: &old.address,
            key: &after.key,
            columns,
            projected,
        }))
    }
}
