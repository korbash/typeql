//! Public presentation of ID(fact). Only this projection constructs text.
//! All joins, equality, images and grouping keep the original typed layout.
use super::*;
use crate::semantic_plan::identity::{BaseIdentity, ID_ROLE};
use crate::sql::relation::Call;

/// Each leaf contributes a comma followed by one scalar. Empty keys contribute
/// nothing. Strip the first separator once, after concatenating all children.
struct Parts {
    shape: Sql,
    leaves: Sql,
}

fn concat(values: impl IntoIterator<Item = Sql>) -> Sql {
    values
        .into_iter()
        .reduce(|a, b| Sql::binary(crate::formula::Operator::Concat, a, b, false))
        .unwrap_or_else(|| Sql::text(""))
}

fn quoted(name: &str) -> String {
    serde_json::to_string(name).expect("JSON string")
}

impl Parts {
    fn empty(name: &str) -> Self {
        Self {
            shape: Sql::text(quoted(name)),
            leaves: Sql::text(""),
        }
    }

    fn or_else(self, predicate: Sql, other: Self) -> Self {
        Self {
            shape: Sql::case([(predicate.clone(), self.shape)], other.shape),
            leaves: Sql::case([(predicate, self.leaves)], other.leaves),
        }
    }
}

impl Planner<'_> {
    pub(super) fn displayed_id(&mut self, value: &Value, dtype: &Type) -> Result<Sql> {
        let fact = self.role_value(value, ID_ROLE, PhysicalType::Variant);
        let Parts { shape, leaves } = self.id_parts(fact, dtype)?;
        let key = Sql::call(Call::Substr, [leaves, Sql::int(2)]);
        let result = concat([
            Sql::text("{\"type\":"),
            shape,
            Sql::text(",\"key\":["),
            key,
            Sql::text("]}"),
        ]);
        // A missing ID (e.g. outside the domain of a published formula)
        // remains different from the present ID of the null fact.
        Ok(if value.is_present_product() {
            result
        } else {
            Sql::case([(value.sql.clone().is_null(false), Sql::null())], result)
        })
    }

    fn id_parts(&mut self, value: Value, dtype: &Type) -> Result<Parts> {
        let null = Type::builtin(BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        if clean.is_empty()? || value.always_null() {
            return Ok(Parts::empty("Null"));
        }
        let present = self.present_id(&value, &clean)?;
        Ok(if dtype.disjoint(&null)? || value.is_present_product() {
            present
        } else {
            present.or_else(value.sql.is_null(true), Parts::empty("Null"))
        })
    }

    fn present_id(&mut self, value: &Value, dtype: &Type) -> Result<Parts> {
        use crate::sets::Node;
        let dtype = dtype.carrier();
        match dtype.logical_node() {
            Some(Node::Literal { primitive, .. }) => return self.present_id(value, primitive),
            Some(Node::Union { parts }) => {
                let mut shapes = Vec::new();
                let mut leaves = Vec::new();
                for part in parts {
                    let when = self.type_matches(value, part)?;
                    if when.constant_bool() != Some(false) {
                        let arm = self.present_id(value, part)?;
                        shapes.push((when.clone(), arm.shape));
                        leaves.push((when, arm.leaves));
                    }
                }
                let absent = Parts::empty("Null");
                return Ok(Parts {
                    shape: Self::combine_display(shapes, absent.shape),
                    leaves: Self::combine_display(leaves, absent.leaves),
                });
            }
            _ => {}
        }
        if dtype.is_unit_carrier() {
            return Ok(Parts::empty("Unit"));
        }
        if let Some(fields) = dtype.product_layout(&Type::builtin(BuiltinKind::Null))? {
            let positional = fields.first().is_some_and(|field| field.name == "1");
            let mut shape = vec![Sql::text(if positional { "[" } else { "{" })];
            let mut leaves = Vec::new();
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    shape.push(Sql::text(","));
                }
                if !positional {
                    shape.push(Sql::text(format!("{}:", quoted(&field.name))));
                }
                let part = self.role_value(value, &field.name, PhysicalType::Variant);
                let child = self.id_parts(part, &field.dtype)?;
                shape.push(child.shape);
                leaves.push(child.leaves);
            }
            shape.push(Sql::text(if positional { "]" } else { "}" }));
            return Ok(Parts {
                shape: concat(shape),
                leaves: concat(leaves),
            });
        }
        if let Some(root) = dtype.nominal_root() {
            let base = BaseIdentity::Declared(root.clone());
            let schema = self.reference_identity(dtype)?;
            // A nullable or structured alternative key cannot be flattened
            // by deleting its null leaves. Distinct tuples could then print
            // as the same nominal ID. Require a canonical key in that case.
            if let Some(key) = &schema {
                crate::semantic_plan::identity::validate_base_key(
                    key,
                    &Type::builtin(BuiltinKind::Null),
                )?;
            }
            let carrier = match &schema {
                Some(key) => PhysicalType::logical(key)?,
                None => value.sql.physical(),
            };
            let payload = self.payload(value, &base, carrier);
            let leaves = if let Some(key) = schema {
                self.id_parts(Value::plain(payload), &key)?.leaves
            } else {
                concat([Sql::text(","), json_text_value(payload)?])
            };
            return Ok(Parts {
                shape: Sql::text(format!(
                    "{{\"@base\":[{},{}]}}",
                    quoted(&root.namespace),
                    quoted(&root.name)
                )),
                leaves,
            });
        }
        let kind = self.read_kind(dtype)?;
        let part = self.read_kind_value(value.clone(), kind.as_ref())?;
        let (name, sql) = match dtype {
            Type::Base(BaseIdentity::Builtin(BuiltinKind::Time)) => {
                let source = part.sql.physical();
                (
                    "DateTime",
                    scalar::widen(&part.sql, source, PhysicalType::Timestamp)?,
                )
            }
            Type::Base(BaseIdentity::Builtin(other)) => (other.name(), part.sql),
            _ => return type_error(),
        };
        Ok(Parts {
            shape: Sql::text(quoted(name)),
            leaves: concat([Sql::text(","), json_text_value(sql)?]),
        })
    }
}
