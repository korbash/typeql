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
    fn empty(name: &str, embedded: bool) -> Self {
        Self {
            shape: Sql::text(if embedded {
                quoted(name)
            } else {
                name.to_string()
            }),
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
    pub(in crate::sql::planner) fn identity_type(
        &mut self,
        value: Value,
        shape: &Type,
    ) -> Result<Sql> {
        let null = Type::builtin(BuiltinKind::Null);
        let Some(fields) = shape.product_layout(&null)? else {
            return type_error();
        };
        if !crate::semantic_plan::identity::is_system_id(&fields) {
            return type_error();
        }
        let fact = self.role_value(&value, ID_ROLE, PhysicalType::Variant);
        let ty = self.id_parts(fact, &fields[0].dtype, false)?.shape;
        Ok(if value.is_present_product() {
            ty
        } else {
            Sql::case([(value.sql.is_null(false), Sql::null())], ty)
        })
    }

    pub(super) fn displayed_id(&mut self, value: &Value, dtype: &Type) -> Result<Sql> {
        let fact = self.role_value(value, ID_ROLE, PhysicalType::Variant);
        let result = self.identity_json(fact, dtype)?;
        // A missing ID (e.g. outside the domain of a published formula)
        // remains different from the present ID of the null fact.
        Ok(if !value.sql.nullable() {
            result
        } else {
            Sql::case([(value.sql.clone().is_null(false), Sql::null())], result)
        })
    }

    /// A missing reference is SQL NULL. Only an explicit .id on a nullable
    /// value produces the ID of the null fact.
    pub(super) fn reference_json(&mut self, value: Value, dtype: &Type) -> Result<Sql> {
        if value.always_null() {
            return Ok(scalar::typed_null(PhysicalType::Text));
        }
        let present = !value.sql.nullable();
        let raw = value.sql.clone();
        let result = self.identity_json(value, dtype)?;
        Ok(if present {
            result
        } else {
            Sql::case([(raw.is_null(false), Sql::null())], result)
        })
    }

    fn identity_json(&mut self, fact: Value, dtype: &Type) -> Result<Sql> {
        let Parts { shape, leaves } = self.id_parts(fact, dtype, true)?;
        Ok(concat([
            Sql::text("{\"type\":"),
            shape,
            Sql::text(",\"key\":["),
            Sql::call(Call::Substr, [leaves, Sql::int(2)]),
            Sql::text("]}"),
        ]))
    }

    fn id_parts(&mut self, value: Value, dtype: &Type, embedded: bool) -> Result<Parts> {
        let null = Type::builtin(BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        if clean.is_empty()? || value.always_null() {
            return Ok(Parts::empty("Null", embedded));
        }
        let present = self.present_id(&value, &clean, embedded)?;
        Ok(if dtype.disjoint(&null)? || value.is_present_product() {
            present
        } else {
            present.or_else(value.sql.is_null(true), Parts::empty("Null", embedded))
        })
    }

    fn present_id(&mut self, value: &Value, dtype: &Type, embedded: bool) -> Result<Parts> {
        use crate::sets::Node;
        let dtype = dtype.carrier();
        match dtype.logical_node() {
            Some(Node::Literal { primitive, .. }) => {
                return self.present_id(value, primitive, embedded)
            }
            Some(Node::Union { parts }) => {
                let mut shapes = Vec::new();
                let mut leaves = Vec::new();
                for part in parts {
                    let when = self.type_matches(value, part)?;
                    if when.constant_bool() != Some(false) {
                        let arm = self.present_id(value, part, embedded)?;
                        shapes.push((when.clone(), arm.shape));
                        leaves.push((when, arm.leaves));
                    }
                }
                let absent = Parts::empty("Null", embedded);
                return Ok(Parts {
                    shape: Self::combine_display(shapes, absent.shape),
                    leaves: Self::combine_display(leaves, absent.leaves),
                });
            }
            _ => {}
        }
        if dtype.is_unit_carrier() {
            return Ok(Parts::empty("Unit", embedded));
        }
        if let Some(fields) = dtype.product_layout(&Type::builtin(BuiltinKind::Null))? {
            let positional = fields.first().is_none_or(|field| field.name == "1");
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
                let child = self.id_parts(part, &field.dtype, true)?;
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
            let schema = if let Some(key) = self.history_identity(dtype)? {
                // The family already validated id and revision separately.
                // Recursion below concatenates their leaves in that order.
                Some(key)
            } else {
                // A nullable or structured alternative key cannot be flattened
                // by deleting its null leaves. Distinct tuples could then print
                // as the same nominal ID. Require a canonical key in that case.
                let schema = self.reference_key_metric(dtype)?.map(|(_, key)| key);
                if let Some(key) = &schema {
                    crate::semantic_plan::identity::validate_base_key(
                        key,
                        &Type::builtin(BuiltinKind::Null),
                    )?;
                }
                schema
            };
            let carrier = match &schema {
                Some(key) => PhysicalType::logical(key)?,
                None => value.sql.physical(),
            };
            let payload = self.payload(value, &base, carrier);
            let leaves = if let Some(key) = schema {
                self.id_parts(Value::plain(payload), &key, true)?.leaves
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
            shape: Sql::text(if embedded {
                quoted(name)
            } else {
                name.to_string()
            }),
            leaves: concat([Sql::text(","), json_text_value(sql)?]),
        })
    }
}

#[test]
fn history_ids_concatenate_the_declared_key_and_only_the_state_revision(
) -> std::result::Result<(), crate::CoreError> {
    use crate::formula::ValueShape;
    use crate::history;
    use crate::semantic_plan::{evaluation::Evaluator, identity::NominalDeclKey};
    use crate::sql::planner::{self, Attempt};
    use crate::sql::relation::{self, Dialect, Select};
    use crate::storage::{
        cell_operation::{Operation, SetRecipe},
        CellId, CellName, CellNameKey, NameMetadata, Store,
    };

    let store = Store::memory()?;
    let integer = Type::refined(
        Type::builtin(BuiltinKind::Number),
        crate::sets::Predicate::Integer,
    );
    let mut types = store.sdk_types().clone();
    types.insert("Integer".into(), integer.clone());
    let mut evaluator = Evaluator::new(&types)?;
    let mut save = |op, inputs: &[CellId]| {
        let formula = history::recipe(op, inputs.iter().copied());
        let completed = evaluator.evaluate(&formula, store.fetch())?;
        store.save_cell(formula, completed)
    };
    let pair = Type::named_product(&[
        ("sku".into(), integer.clone()),
        ("shop".into(), integer.clone()),
    ])?;
    let revision = save(Operation::Set(SetRecipe::Structural(integer)), &[])?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    for (name, dtype, expected) in [
        ("Pair", pair, ",7,11"),
        ("Singleton", Type::builtin(BuiltinKind::Unit), ""),
    ] {
        let family = NominalDeclKey {
            namespace: "inventory".into(),
            name: name.into(),
        };
        let ty = save(Operation::Set(SetRecipe::Structural(dtype.clone())), &[])?;
        let source = save(Operation::HistoryFamily(family.clone()), &[ty, revision])?;
        let live = save(Operation::HistoryBranch(Some(1)), &[source])?;
        let deleted = save(Operation::HistoryBranch(None), &[source])?;
        let history = save(Operation::History, &[source, live, deleted])?;
        let id = save(Operation::HistoryProjection("id".into()), &[history])?;
        let rev = save(Operation::HistoryProjection("revision".into()), &[history])?;
        save(history::state_key(history)?.operation, &[id, rev])?;
        store.cell_put_name(
            &CellNameKey::object("inventory", name),
            &CellName {
                cell: history,
                source: None,
                metadata: NameMetadata::fixture("fixture", None, None),
            },
        )?;
        // The logical family owns these layouts even with no stored
        // implementation or current table. Exercise the output projection
        // before stripping the initial comma and wrapping the public JSON.
        let sql = relation::with_interning(|| -> Result<_> {
            let attempt = Attempt::direct(&store);
            let local = Default::default();
            let conditions = Default::default();
            let decisions = Default::default();
            let mut planner =
                planner::planner(&attempt, &local, &conditions, &decisions, None)?;
            let key = if dtype.is_unit_carrier() {
                Value::unit()
            } else {
                let shape = planner.shape(ValueShape::Roles(vec!["shop".into(), "sku".into()]));
                planner.construct_product(
                    shape,
                    vec![Value::plain(Sql::int(7)), Value::plain(Sql::int(11))],
                )
            };
            let shape = planner.shape(ValueShape::Roles(vec!["id".into(), "revision".into()]));
            let state =
                planner.construct_product(shape, vec![key.clone(), Value::plain(Sql::int(23))]);
            let present = |planner: &mut Planner<'_>, value: Value, root| {
                let base = BaseIdentity::Declared(root);
                planner.present_id(
                    &value.as_fact(Some(base.clone()), None),
                    &Type::Base(base),
                    true,
                )
            };
            // No visible metric or table is needed to show the same stable
            // reference as a column, as a value in JSON or when absent.
            let base = BaseIdentity::Declared(history::role(&family, "key"));
            let key_type = Type::Base(base.clone());
            let reference = key.clone().as_fact(Some(base), None);
            let shown = planner.displayed(reference.clone(), &key_type)?;
            let nested = planner.json_value(reference, &key_type)?;
            let missing = planner.displayed(Value::null(), &key_type)?;
            let object = present(&mut planner, key, history::role(&family, "key"))?;
            let state = present(&mut planner, state, family)?;
            let output = Select::new(vec![
                object.leaves.aliased("object_key"),
                state.leaves.aliased("state_key"),
                shown.aliased("reference"),
                nested.aliased("nested"),
                missing.aliased("missing"),
            ])
            .query();
            let roles = planner::output_roles(&mut planner);
            Ok(
                relation::normalize_for(&[], &output, &roles, &planner.layouts, Dialect::Sqlite)?
                    .print()?,
            )
        })
        .map_err(planner::Failure::into_error)?;
        let (key, state, shown, nested, missing): (String, String, String, String, Option<String>) = db
            .query_row(&sql, [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
            })
            .unwrap_or_else(|error| panic!("{error}\n{sql}"));
        assert_eq!(key, expected, "{sql}");
        assert_eq!(state, format!("{expected},23"), "{sql}");
        let id: serde_json::Value = serde_json::from_str(&shown).unwrap();
        let root = history::role(&NominalDeclKey {
            namespace: "inventory".into(),
            name: name.into(),
        }, "key");
        assert_eq!(id["type"], serde_json::json!({"@base":[root.namespace, root.name]}));
        assert_eq!(id["key"].to_string(), format!("[{}]", expected.trim_start_matches(',')));
        assert_eq!(nested, shown, "{sql}");
        assert_eq!(missing, None, "{sql}");
    }
    Ok(())
}
