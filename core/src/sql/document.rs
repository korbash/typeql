//! Physical representation of a fixed product. Only the storage boundary
//! sees a document. The planner still receives a product of typed values.
use super::{
    literal,
    relation::{Binary, Unary},
    Call, PhysicalType as P, Result, Shape, Sql, ValueOp,
};
use crate::{
    model::{DocumentFormat, DocumentPath, DocumentStorage, StoredKey},
    semantic_plan::{identity::BuiltinKind, Type},
    sets::{Node, Predicate},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Op {
    Root(Option<DocumentStorage>),
    Representative,
    NumericText { integer: bool },
    Kind,
    Length,
    Read(P),
    Pack { positional: bool },
}

impl Op {
    pub(super) fn physical(self) -> P {
        match self {
            Self::Root(_) | Self::Representative | Self::Pack { .. } => P::Variant,
            Self::Kind => P::Text,
            Self::NumericText { .. } => P::Bool,
            Self::Length => P::Int,
            Self::Read(ty) => ty,
        }
    }
}

fn eq(left: Sql, right: Sql) -> Sql {
    Sql::compare(Binary::NullSafe, left, right, true)
}

fn not(value: Sql) -> Sql {
    Sql::unary(Unary::Not, value, true)
}

fn all(values: impl IntoIterator<Item = Sql>) -> Sql {
    Sql::predicates(true, true, values)
}

// Product role names are identifiers. The dialect printer quotes the
// complete path as a string literal, never a fragment of SQL.
struct Path<'a> {
    logical: DocumentPath<'a>,
    root: Sql,
    path: String,
    legacy: bool,
}

impl<'a> Path<'a> {
    fn new(raw: Sql, format: Option<&'a DocumentFormat>) -> Self {
        Self {
            logical: DocumentPath::new(format),
            root: Sql::call(
                Call::Document(Op::Root(format.and_then(DocumentFormat::storage))),
                [raw],
            ),
            path: String::new(),
            legacy: false,
        }
    }

    fn child(&self, name: &str, index: usize) -> Self {
        let (name, logical) = self.logical.child(name);
        let path = if self.legacy || name.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            format!("{}[{index}]", self.path)
        } else if self.path.is_empty() {
            name.to_owned()
        } else {
            format!("{}.{name}", self.path)
        };
        Self {
            logical,
            root: self.root.clone(),
            path,
            legacy: self.legacy,
        }
    }

    fn at(&self, op: Op) -> Sql {
        Sql::call(
            Call::Document(op),
            [self.root.clone(), Sql::text(self.path.clone())],
        )
    }

    fn kind(&self, name: &str) -> Sql {
        eq(self.at(Op::Kind), Sql::text(name))
    }

    fn decode(
        &self,
        layout: &StoredKey,
        shape: &mut impl FnMut(&[String]) -> Shape,
    ) -> Result<Sql> {
        match layout {
            StoredKey::Scalar(ty) => Ok(self.at(Op::Read(*ty))),
            StoredKey::Product { fields } => {
                let mut values = Vec::with_capacity(fields.len());
                let mut roles = Vec::with_capacity(fields.len());
                for (index, (role, key)) in fields.iter().enumerate() {
                    roles.push(role.clone());
                    values.push(self.child(role, index).decode(key, shape)?);
                }
                let product = Sql::value(ValueOp::Product(shape(&roles)), values);
                let kind = if self.legacy || roles[0] == "1" {
                    "array"
                } else {
                    "object"
                };
                Ok(Sql::case([(self.kind(kind), product)], Sql::null()))
            }
            _ => Err("expected a fixed product layout".into()),
        }
    }

    fn valid(&self, dtype: &Type) -> Result<Sql> {
        crate::interrupt::check()?;
        let null = Type::builtin(BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        let present = self.present(&clean)?;
        if self.path.is_empty() || dtype.disjoint(&null)? {
            return Ok(present);
        }
        Ok(Sql::predicates(false, true, [self.kind("null"), present]))
    }

    // Test the whole alternative. Testing each projection of a union
    // independently would lose correlations between sibling fields.
    fn present(&self, dtype: &Type) -> Result<Sql> {
        if dtype.is_empty()? {
            return Ok(Sql::bool(false));
        }
        match dtype.expanded_set_node() {
            Some(Node::Union { parts } | Node::Intersection { parts }) => {
                let and = matches!(dtype.expanded_set_node(), Some(Node::Intersection { .. }));
                let arms = parts
                    .iter()
                    .map(|t| self.present(t))
                    .collect::<Result<Vec<_>>>()?;
                return Ok(Sql::predicates(and, true, arms));
            }
            Some(Node::Negate { parent }) => return Ok(not(self.present(parent)?)),
            Some(Node::Product { fields }) => {
                let positional = fields.first().is_none_or(|field| field.name == "1");
                let mut tests = vec![self.kind(if positional { "array" } else { "object" })];
                if positional {
                    tests.push(eq(self.at(Op::Length), Sql::int(fields.len() as u64)));
                }
                for (index, field) in fields.iter().enumerate() {
                    tests.push(self.child(&field.name, index).valid(&field.dtype)?);
                }
                return Ok(all(tests));
            }
            Some(Node::Literal { primitive, value }) => {
                return Ok(all([
                    self.present(primitive)?,
                    eq(self.at(Op::Read(P::logical(primitive)?)), literal(value)?),
                ]));
            }
            Some(Node::Refinement { parent, predicate }) => {
                let refinement = match predicate {
                    // Snowflake may represent an exact integer as DECIMAL.
                    // Check the unrounded number and its target range.
                    Predicate::Integer => all([
                        self.at(Op::Read(P::Int)).is_null(true),
                        Sql::call(Call::IsInteger, [self.at(Op::Read(P::Decimal))]),
                    ]),
                    Predicate::NonZero => not(eq(self.at(Op::Read(P::Decimal)), Sql::int(0))),
                    Predicate::Text(parser) => {
                        use crate::sets::TextParser;
                        let text = self.at(Op::Read(P::Text));
                        match parser {
                            TextParser::Number | TextParser::Integer => Sql::call(
                                Call::Document(Op::NumericText {
                                    integer: *parser == TextParser::Integer,
                                }),
                                [text],
                            ),
                            _ => super::scalar::try_text(&text, *parser)?.is_null(true),
                        }
                    }
                    Predicate::Temporal { .. } if P::logical(dtype)? == P::Date => {
                        return Ok(all([
                            self.kind("text"),
                            self.at(Op::Read(P::Date)).is_null(true),
                        ]));
                    }
                    _ => return Err("unsupported temporal refinement in stored product".into()),
                };
                return Ok(all([self.present(parent)?, refinement]));
            }
            _ => {}
        }
        if *dtype == Type::builtin(BuiltinKind::Null) {
            return Ok(Sql::bool(false));
        }
        if !matches!(
            dtype,
            Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(_))
        ) {
            return Err("stored product requires a supported scalar or product type".into());
        }
        Ok(match P::logical(dtype)? {
            P::Bool => self.kind("boolean"),
            P::Text => self.kind("text"),
            P::Int => self.kind("integer"),
            P::Decimal | P::Double => all([
                Sql::predicates(false, true, [self.kind("number"), self.kind("integer")]),
                self.at(Op::Read(P::Decimal)).is_null(true),
            ]),
            ty @ (P::Date | P::Time | P::Timestamp) => {
                all([self.kind("text"), self.at(Op::Read(ty)).is_null(true)])
            }
            P::Variant => return Err("ambiguous scalar in stored product".into()),
        })
    }
}

/// Read a discriminator without assuming membership in the reader's
/// domain. A missing or wrongly typed path cannot turn into a matching
/// discriminator through SQLite coercion or Snowflake rounding.
pub(super) fn selector(
    raw: Sql,
    roles: &[String],
    carrier: P,
    storage: Option<&DocumentFormat>,
) -> Result<Sql> {
    let mut at = Path::new(raw, storage);
    for role in roles {
        let index = role
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .unwrap_or(0);
        at = at.child(role, index);
    }
    let read = at.at(Op::Read(carrier));
    let valid = match carrier {
        P::Text => at.kind("text"),
        P::Bool => at.kind("boolean"),
        P::Int => at.present(&Type::refined(
            Type::builtin(BuiltinKind::Number),
            Predicate::Integer,
        ))?,
        P::Decimal | P::Double => at.present(&Type::builtin(BuiltinKind::Number))?,
        P::Date | P::Timestamp | P::Time => at.kind("text"),
        P::Variant => return Err("a row selector needs a scalar role".into()),
    };
    Ok(Sql::case([(valid, read)], Sql::null()))
}

/// SQL NULL of the whole column is checked by the existing row/branch
/// contract. JSON null at the root is not a product. A missing child or
/// a JSON null child denotes Null only where the role admits it.
pub(super) fn invalid(raw: Sql, dtype: &Type, storage: Option<&DocumentFormat>) -> Result<Sql> {
    let path = Path::new(raw.clone(), storage);
    Ok(all([raw.is_null(true), not(path.valid(dtype)?)]))
}

/// Compare only typed observations. Extra keys, whitespace and property
/// order have no logical meaning, including on an independently packed copy.
pub(super) fn same(
    left: Sql,
    right: Sql,
    dtype: &Type,
    formats: [Option<&DocumentFormat>; 2],
) -> Result<Sql> {
    fn compare(a: Path<'_>, b: Path<'_>, dtype: &Type) -> Result<Sql> {
        let null = Type::builtin(BuiltinKind::Null);
        if let Some(fields) = dtype.product_layout(&null)? {
            let mut tests = vec![eq(a.at(Op::Kind), b.at(Op::Kind))];
            for (i, field) in fields.iter().enumerate() {
                tests.push(compare(
                    a.child(&field.name, i),
                    b.child(&field.name, i),
                    &field.dtype,
                )?);
            }
            return Ok(all(tests));
        }
        let read = Op::Read(P::logical(dtype)?);
        Ok(eq(a.at(read), b.at(read)))
    }
    compare(
        Path::new(left, formats[0]),
        Path::new(right, formats[1]),
        dtype,
    )
}

pub(super) fn fixed(layout: &StoredKey) -> bool {
    match layout {
        StoredKey::Scalar(ty) => *ty != P::Variant,
        StoredKey::Product { fields } => {
            !fields.is_empty() && fields.iter().all(|(_, field)| fixed(field))
        }
        _ => false,
    }
}

pub(super) fn decode(
    raw: Sql,
    storage: Option<&DocumentFormat>,
    layout: &StoredKey,
    shape: &mut impl FnMut(&[String]) -> Shape,
) -> Result<Sql> {
    let mut path = Path::new(raw, storage);
    let value = path.decode(layout, shape)?;
    // Before named storage, a trusted Snowflake column could already
    // contain all roles in storage order, recursively, as arrays.
    // An explicit key map describes an object, never that legacy layout.
    if !matches!(storage, Some(DocumentFormat::Mapped(..)))
        && matches!(layout, StoredKey::Product { fields } if fields.len() > 1 && fields[0].0 != "1")
    {
        path.legacy = true;
        return Ok(Sql::case(
            [(path.kind("array"), path.decode(layout, shape)?)],
            value,
        ));
    }
    Ok(value)
}
