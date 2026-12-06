//! Literal membership and symbolic membership formulas.
use crate::{
    semantic_plan::{identity::BuiltinKind, Type},
    sets::Node,
    storage::cell_operation::Datum,
    temporal::Types,
};

pub(crate) fn contains(
    target: &Type,
    value: &Datum,
    types: &Types,
) -> Result<bool, crate::CoreError> {
    if matches!(value, Datum::Null) {
        return target.disjoint(types.require("Null")?).map(|v| !v);
    }
    match target.logical_node() {
        Some(Node::Product {
            fields,
            left,
            right,
        }) => {
            if target.has_position_roles() {
                let Datum::List(values) = value else {
                    return Ok(false);
                };
                if values.len() != fields.len() {
                    return Ok(false);
                }
                for (field, value) in fields.iter().zip(values) {
                    if !contains(&field.dtype, value, types)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            } else if !fields.is_empty() {
                let Datum::Record(values) = value else {
                    return Ok(false);
                };
                if values
                    .keys()
                    .any(|name| !fields.iter().any(|f| &f.name == name))
                {
                    return Ok(false);
                }
                for field in fields {
                    if !contains(
                        &field.dtype,
                        values.get(&field.name).unwrap_or(&Datum::Null),
                        types,
                    )? {
                        return Ok(false);
                    }
                }
                Ok(true)
            } else {
                let Datum::List(values) = value else {
                    return Ok(false);
                };
                let [left_value, right_value] = values.as_slice() else {
                    return Ok(false);
                };
                Ok(contains(left, left_value, types)? && contains(right, right_value, types)?)
            }
        }
        Some(Node::Union { parts }) => {
            for part in parts {
                if contains(part, value, types)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Some(Node::Intersection { parts }) => {
            for part in parts {
                if !contains(part, value, types)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Some(Node::Negate { parent }) => contains(parent, value, types).map(|v| !v),
        _ => {
            let name = match value {
                Datum::String(_) => "String",
                Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_) => "Number",
                Datum::Boolean(_) => "Bool",
                _ => return Ok(false),
            };
            types.require(name)?.literal(value)?.subtype(target)
        }
    }
}
pub(crate) fn accepts(
    target: &Type,
    value: &Datum,
    types: &Types,
) -> Result<bool, crate::CoreError> {
    if let Some(Node::Union { parts }) = target.set_node() {
        for part in parts {
            if accepts(part, value, types)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if let Some(Node::Intersection { parts }) = target.set_node() {
        for part in parts {
            if !accepts(part, value, types)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if let Some(accepted) = crate::temporal::accepts_literal(target, value, types)? {
        return Ok(accepted);
    }
    contains(target, value, types)
}

/// Validate the explicit representation and return the canonical singleton.
/// The declared result type of a constant can be wider than this singleton.
pub(crate) fn typed_literal(
    declared: &Type,
    value: &Datum,
    types: &Types,
) -> Result<(Type, Datum), crate::CoreError> {
    let name = declared.subject_name()?;
    // Strings are quoted as in Lua source; other values print as written.
    let shown = match value {
        Datum::String(text) => format!("'{text}'"),
        value => value.to_string(),
    };
    let invalid = || {
        crate::CoreError::Semantic(crate::error::SemanticError::new(
            crate::error::SemanticErrorKind::InvalidLiteral,
            format!("invalid literal for {name}: {shown}"),
        ))
    };
    let exact = declared.literal(value).map_err(|_| invalid())?;
    // An integer outside the 64-bit range has no exact Integer carrier.
    if let Datum::Number(number) = value {
        let integral = declared.without_null(types.require("Null")?)?;
        if !integral.is_empty()?
            && integral.subtype(types.require("Integer")?)?
            && !(number.fract() == 0. && *number >= i64::MIN as f64 && *number < i64::MAX as f64)
        {
            return Err(invalid());
        }
    }
    if !accepts(declared, value, types)? {
        return Err(invalid());
    }
    let value = match exact.set_node() {
        Some(Node::Literal { primitive, value })
            if *primitive == Type::builtin(BuiltinKind::Time) =>
        {
            value.clone()
        }
        _ => value.clone(),
    };
    Ok((exact, value))
}
/// A logical check is total; these decisions describe owned operations.
#[derive(Clone, Debug)]
pub(crate) enum Check {
    Constant(bool),
    Null {
        negated: bool,
    },
    Equal(Datum),
    EqualInstant {
        value: Datum,
        input_date: bool,
    },
    Not(Box<Check>),
    Union(Vec<Check>),
    Intersection(Vec<Check>),
    Project {
        input: Box<Type>,
        path: Vec<String>,
        check: Box<Check>,
    },
    Product {
        input: Box<Type>,
        left: Box<Check>,
        right: Box<Check>,
    },
    Integer,
    Parse(crate::sets::TextParser),
    Modulo(f64),
    UtcAlignment(Option<String>),
    Lookup(Type),
    /// The value's runtime carrier in a heterogeneous scalar union.
    Carrier(Carrier),
    /// The second check, evaluated only when the first one holds.
    Guarded(Box<Check>, Box<Check>),
}
/// Scalar carriers that a heterogeneous union keeps distinguishable at runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Carrier {
    Unit,
    Product,
    String,
    Number,
    Boolean,
    Instant,
    TimeOfDay,
}
impl Carrier {
    fn of(dtype: &Type) -> Result<Option<Self>, crate::CoreError> {
        use crate::storage_kind::StorageKind as Kind;
        if dtype.is_unit_carrier() {
            return Ok(Some(Self::Unit));
        }
        if matches!(dtype.set_node(), Some(Node::Product { .. })) {
            return Ok(Some(Self::Product));
        }
        Ok(match dtype.storage_kind()? {
            Kind::String => Some(Self::String),
            Kind::Number => Some(Self::Number),
            Kind::Boolean => Some(Self::Boolean),
            Kind::DateTime | Kind::Date => Some(Self::Instant),
            Kind::Time => Some(Self::TimeOfDay),
            _ => None,
        })
    }
    /// SQL `TYPEOF` names of this carrier inside a VARIANT.
    pub(crate) fn sql_types(self) -> &'static [&'static str] {
        match self {
            Self::Unit | Self::Product => &[],
            Self::String => &["VARCHAR"],
            Self::Number => &["INTEGER", "DECIMAL", "DECFLOAT", "DOUBLE"],
            Self::Boolean => &["BOOLEAN"],
            Self::Instant => &["DATE", "TIMESTAMP_TZ", "TIMESTAMP_LTZ", "TIMESTAMP_NTZ"],
            Self::TimeOfDay => &["TIME"],
        }
    }
}
/// Membership in a union of distinct scalar carriers tests the carrier first,
/// then the target within that carrier's alternatives (§3.1).
fn carriers(
    dtype: &Type,
    clean: &Type,
    target: &Type,
    types: &Types,
) -> Result<Option<Check>, crate::CoreError> {
    let Some(Node::Union { parts }) = clean.set_node() else {
        return Ok(None);
    };
    let mut groups = std::collections::BTreeMap::<Carrier, Type>::new();
    for part in parts {
        let Some(carrier) = Carrier::of(part)? else {
            return Ok(None);
        };
        let group = groups.entry(carrier).or_insert_with(Type::empty);
        *group = group.join(part)?;
    }
    if groups.len() < 2 {
        return Ok(None);
    }
    let mut checks = Vec::new();
    for (carrier, group) in groups {
        if group.disjoint(target)? {
            continue;
        }
        checks.push(if group.subtype(target)? {
            Check::Carrier(carrier)
        } else {
            Check::Guarded(
                Box::new(Check::Carrier(carrier)),
                Box::new(symbolic(&group, target, types, false)?),
            )
        });
    }
    let null = types.require("Null")?;
    if !dtype.disjoint(null)? && !target.disjoint(null)? {
        checks.push(Check::Null { negated: false });
    }
    Ok(Some(match checks.len() {
        0 => Check::Constant(false),
        1 => checks.pop().unwrap(),
        _ => Check::Union(checks),
    }))
}
/// Products with the same named roles use the same physical component
/// paths. Check those components without enumerating the product's facts.
fn product_check(
    input: &Type,
    target: &Type,
    types: &Types,
) -> Result<Option<Check>, crate::CoreError> {
    let Some(Node::Product {
        left,
        right,
        fields,
    }) = target.logical_node()
    else {
        return Ok(None);
    };
    let parts = match input.logical_node() {
        Some(Node::Union { parts }) => parts,
        _ => std::slice::from_ref(input),
    };
    for part in parts {
        let Some(Node::Product { fields: actual, .. }) = part.logical_node() else {
            return Ok(None);
        };
        if fields.len() != actual.len()
            || fields
                .iter()
                .zip(actual)
                .any(|(want, have)| want.name != have.name || want.path != have.path)
        {
            return Ok(None);
        }
    }
    // A literal role can decide membership without reading any other
    // component when it separates the entire alternatives.
    if parts.len() > 1 {
        for (index, field) in fields.iter().enumerate() {
            let Some(Node::Literal { value, .. }) = field.dtype.set_node() else {
                continue;
            };
            let crate::datum::Datum::String(_) = value else {
                continue;
            };
            let mut distinguishes = true;
            for part in parts {
                let Some(Node::Product { fields: actual, .. }) = part.logical_node() else {
                    unreachable!()
                };
                if !actual[index].dtype.disjoint(&field.dtype)? && !part.subtype(target)? {
                    distinguishes = false;
                    break;
                }
            }
            if distinguishes {
                return Ok(Some(Check::Project {
                    input: Box::new(input.clone()),
                    path: field.path.clone(),
                    check: Box::new(Check::Equal(value.clone())),
                }));
            }
        }
    }
    let null = types.require("Null")?;
    let left_input = input
        .component("left", true, null)?
        .ok_or("product has no left component")?;
    let right_input = input
        .component("right", true, null)?
        .ok_or("product has no right component")?;
    Ok(Some(Check::Product {
        input: Box::new(input.clone()),
        left: Box::new(symbolic(&left_input, left, types, false)?),
        right: Box::new(symbolic(&right_input, right, types, false)?),
    }))
}

pub(crate) fn symbolic(
    dtype: &Type,
    target: &Type,
    types: &Types,
    population: bool,
) -> Result<Check, crate::CoreError> {
    if population {
        return Ok(Check::Lookup(target.clone()));
    }
    let null = types.require("Null")?;
    if target.subtype(null)? && null.subtype(target)? {
        return Ok(Check::Null { negated: false });
    }
    if target.tag() == "any" {
        return Ok(Check::Constant(true));
    }
    if target.tag() == "empty" {
        return Ok(Check::Constant(false));
    }
    let clean = dtype.without_null(null)?;
    if !population {
        // Full types first: a nullable target accepts a null candidate.
        if dtype.subtype(target)? {
            return Ok(Check::Constant(true));
        }
        if clean.subtype(target)? {
            return Ok(Check::Null { negated: true });
        }
        if dtype.disjoint(target)? {
            return Ok(Check::Constant(false));
        }
        if !matches!(
            target.expanded_set_node(),
            Some(Node::Union { .. } | Node::Intersection { .. } | Node::Negate { .. })
        ) {
            if let Some(check) = carriers(dtype, &clean, target, types)? {
                return Ok(check);
            }
        }
        if let Some(product) = product_check(&clean, target, types)? {
            return Ok(if dtype.disjoint(null)? {
                product
            } else {
                Check::Guarded(Box::new(Check::Null { negated: true }), Box::new(product))
            });
        }
        match target.expanded_set_node() {
            Some(Node::Literal { primitive, value }) => {
                return Ok(if *primitive == Type::builtin(BuiltinKind::Time) {
                    Check::EqualInstant {
                        value: value.clone(),
                        input_date: clean.subtype(types.require("Day")?)?,
                    }
                } else {
                    Check::Equal(value.clone())
                })
            }
            Some(node @ (Node::Union { parts } | Node::Intersection { parts })) => {
                let parts = parts
                    .iter()
                    .map(|part| symbolic(dtype, part, types, false))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(if matches!(node, Node::Union { .. }) {
                    Check::Union(parts)
                } else {
                    Check::Intersection(parts)
                });
            }
            Some(Node::Negate { parent }) => {
                return Ok(Check::Not(Box::new(symbolic(dtype, parent, types, false)?)))
            }
            _ => {}
        }
    }
    if !population
        && target == types.require("Integer")?
        && clean.subtype(types.require("Number")?)?
    {
        return Ok(Check::Integer);
    }
    if !population {
        use crate::sets::Predicate;
        match target.predicate() {
            Some(Predicate::NonZero) if clean.subtype(types.require("Number")?)? => {
                return Ok(Check::Guarded(
                    Box::new(Check::Null { negated: true }),
                    Box::new(Check::Not(Box::new(Check::Equal(Datum::Integer(0))))),
                ));
            }
            Some(Predicate::Text(parser)) if clean.subtype(types.require("String")?)? => {
                return Ok(Check::Parse(parser));
            }
            _ => {}
        }
        if let (Some(target_time), Some(input_time)) = (
            crate::temporal::info(target, types)?,
            crate::temporal::info(dtype, types)?,
        ) {
            if target_time.kind == input_time.kind {
                if let (crate::temporal::Kind::Instant, Some(unit)) =
                    (target_time.kind, target_time.unit)
                {
                    let round = crate::temporal::method(dtype, unit.method(), types)?
                        .ok_or("missing temporal membership rounding")?;
                    return Ok(Check::UtcAlignment(round.call));
                } else if let Some(step) = target_time.step {
                    return Ok(Check::Modulo(step));
                }
            }
        }
    }
    Ok(Check::Lookup(target.clone()))
}
