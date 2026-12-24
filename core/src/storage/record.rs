//! Compact redb rows. Serde numbers struct fields in declaration order on
//! input. Write these numbers directly, counting omitted fields as well.
//! Pure positional arrays would shift later fields after a skip_serializing_if;
//! the bodies of adjacently tagged variants also require a map on input.
//! Tuples and externally tagged variants use the ordinary compact encoder.
//! Actual map keys (including user-supplied strings) are data.
use super::Result;
use serde::{
    de::DeserializeOwned,
    ser::{self, SerializeMap, SerializeTuple},
    Serialize, Serializer,
};

pub(super) fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    rmp_serde::to_vec(&row(value))
        .map_err(|error| crate::CoreError::Storage(format!("storage encode: {error}")))
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    rmp_serde::from_slice(bytes)
        .map_err(|error| crate::CoreError::Storage(format!("storage decode: {error}")))
}

// Keep the adapter on each nested value. No intermediate value tree or
// serializer options shared with canonical keys, reports or Lua packets.
struct Row<T>(T, Context);

#[derive(Clone, Copy)]
enum Context {
    Value,
    CellId,
    Expression,
    Field,
}

fn row<T>(value: T) -> Row<T> {
    Row(value, Context::Value)
}

impl<T: Serialize + ?Sized> Serialize for Row<&T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(Row(serializer, self.1))
    }
}

type Encoded<T, E> = std::result::Result<T, E>;

macro_rules! scalar {
    ($($method:ident($($arg:ident: $ty:ty),*)),* $(,)?) => {$(
        fn $method(self, $($arg: $ty),*) -> Encoded<Self::Ok, Self::Error> {
            self.0.$method($($arg),*)
        }
    )*};
}

impl<S: Serializer> Serializer for Row<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Row<S::SerializeSeq>;
    type SerializeTuple = Row<S::SerializeTuple>;
    type SerializeTupleStruct = Row<S::SerializeTupleStruct>;
    type SerializeTupleVariant = Row<S::SerializeTupleVariant>;
    type SerializeMap = Row<S::SerializeMap>;
    type SerializeStruct = Fields<S>;
    type SerializeStructVariant = Row<S::SerializeStructVariant>;

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }

    scalar! {
        serialize_bool(value: bool), serialize_char(value: char),
        serialize_i8(value: i8), serialize_i16(value: i16), serialize_i32(value: i32),
        serialize_i64(value: i64), serialize_i128(value: i128),
        serialize_u8(value: u8), serialize_u16(value: u16), serialize_u32(value: u32),
        serialize_u64(value: u64), serialize_u128(value: u128),
        serialize_f32(value: f32), serialize_f64(value: f64),
        serialize_bytes(value: &[u8]),
        serialize_none(), serialize_unit(), serialize_unit_struct(name: &'static str),
        serialize_unit_variant(name: &'static str, index: u32, variant: &'static str),
    }

    fn serialize_str(self, value: &str) -> Encoded<Self::Ok, Self::Error> {
        if matches!(self.1, Context::CellId) {
            let id = value.parse::<super::CellId>().map_err(ser::Error::custom)?;
            if let Some(slot) = super::cells::input_slot(&id) {
                return self.0.serialize_u64(slot);
            }
            return self.0.serialize_bytes(id.as_bytes());
        }
        if matches!(self.1, Context::Field) {
            let index = crate::formula::fields::index(value)
                .ok_or_else(|| ser::Error::custom("unknown expression field"))?;
            return self.0.serialize_u64(index as u64);
        }
        self.0.serialize_str(value)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Encoded<Self::Ok, Self::Error> {
        self.0.serialize_some(&row(value))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Encoded<Self::Ok, Self::Error> {
        if name == super::cells::CELL_ID_WIRE {
            return value.serialize(Row(self.0, Context::CellId));
        }
        self.0.serialize_newtype_struct(name, &row(value))
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Encoded<Self::Ok, Self::Error> {
        let context = match (name, variant) {
            ("Expr", "Node") => Context::Expression,
            _ => Context::Value,
        };
        self.0
            .serialize_newtype_variant(name, index, variant, &Row(value, context))
    }
    fn serialize_seq(self, len: Option<usize>) -> Encoded<Self::SerializeSeq, Self::Error> {
        self.0.serialize_seq(len).map(row)
    }
    fn serialize_tuple(self, len: usize) -> Encoded<Self::SerializeTuple, Self::Error> {
        self.0.serialize_tuple(len).map(row)
    }
    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Encoded<Self::SerializeTupleStruct, Self::Error> {
        self.0.serialize_tuple_struct(name, len).map(row)
    }
    fn serialize_tuple_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Encoded<Self::SerializeTupleVariant, Self::Error> {
        self.0
            .serialize_tuple_variant(name, index, variant, len)
            .map(row)
    }
    fn serialize_map(self, len: Option<usize>) -> Encoded<Self::SerializeMap, Self::Error> {
        self.0.serialize_map(len).map(|map| Row(map, self.1))
    }
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Encoded<Self::SerializeStruct, Self::Error> {
        // Serde internally tagged enums consume the tag first in a sequence;
        // their map form would require the literal tag name.
        if name == "SelectionCondition" {
            return self.0.serialize_tuple(len).map(Fields::Tagged);
        }
        Ok(Fields::Numbered(self.0.serialize_map(Some(len))?, 0))
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Encoded<Self::SerializeStructVariant, Self::Error> {
        self.0
            .serialize_struct_variant(name, index, variant, len)
            .map(row)
    }
}

macro_rules! sequence {
    ($kind:ident, $method:ident) => {
        impl<S: ser::$kind> ser::$kind for Row<S> {
            type Ok = S::Ok;
            type Error = S::Error;

            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Encoded<(), Self::Error> {
                self.0.$method(&row(value))
            }
            fn end(self) -> Encoded<Self::Ok, Self::Error> {
                self.0.end()
            }
        }
    };
}

sequence!(SerializeSeq, serialize_element);
sequence!(SerializeTuple, serialize_element);
sequence!(SerializeTupleStruct, serialize_field);
sequence!(SerializeTupleVariant, serialize_field);

impl<S: SerializeMap> SerializeMap for Row<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Encoded<(), Self::Error> {
        let context = match self.1 {
            Context::Expression => Context::Field,
            _ => Context::Value,
        };
        self.0.serialize_key(&Row(key, context))
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Encoded<(), Self::Error> {
        self.0.serialize_value(&row(value))
    }
    fn end(self) -> Encoded<Self::Ok, Self::Error> {
        self.0.end()
    }
}

enum Fields<S: Serializer> {
    Numbered(S::SerializeMap, u64),
    Tagged(S::SerializeTuple),
}

impl<S: Serializer> ser::SerializeStruct for Fields<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        _: &'static str,
        value: &T,
    ) -> Encoded<(), Self::Error> {
        match self {
            Self::Numbered(map, number) => {
                map.serialize_entry(number, &row(value))?;
                *number += 1;
                Ok(())
            }
            Self::Tagged(tuple) => tuple.serialize_element(&row(value)),
        }
    }
    fn skip_field(&mut self, _: &'static str) -> Encoded<(), Self::Error> {
        match self {
            Self::Numbered(_, number) => {
                *number += 1;
                Ok(())
            }
            Self::Tagged(_) => Err(ser::Error::custom("sparse internally tagged row")),
        }
    }
    fn end(self) -> Encoded<Self::Ok, Self::Error> {
        match self {
            Self::Numbered(map, _) => map.end(),
            Self::Tagged(tuple) => tuple.end(),
        }
    }
}

impl<S: ser::SerializeStructVariant> ser::SerializeStructVariant for Row<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Encoded<(), Self::Error> {
        self.0.serialize_field(key, &row(value))
    }
    fn skip_field(&mut self, _: &'static str) -> Encoded<(), Self::Error> {
        Err(ser::Error::custom("sparse externally tagged row"))
    }
    fn end(self) -> Encoded<Self::Ok, Self::Error> {
        self.0.end()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lua_boundary::{LogicalShape, ModuleOutput},
        refresh::{Address, Changes, Fill, SchemaPolicy},
        storage::{
            bindings::{BindingCell, Representation, Storage, TableStorage},
            cell_operation::Operation,
            modules::ModuleRecord,
            CellId, CellInput, CellNameKey,
        },
    };
    use std::collections::BTreeMap;

    #[test]
    fn omitted_fields_keep_their_slots_in_nested_contracts() {
        use crate::model::{DocumentFormat, DocumentStorage};
        use crate::refresh::{Refresh, RefreshMode};

        let key = Some(vec!["K".to_owned()]);
        let formats = BTreeMap::from([
            (
                "BODY".to_owned(),
                DocumentFormat::Storage(DocumentStorage::Variant),
            ),
            (
                "META".to_owned(),
                DocumentFormat::Storage(DocumentStorage::Text),
            ),
            (
                "NESTED".to_owned(),
                DocumentFormat::Mapped(
                    None,
                    BTreeMap::from([("child.number".into(), "id".into())]),
                ),
            ),
        ]);
        let writer = Fill::Refresh(Refresh {
            mode: RefreshMode::Full,
            every: None,
        });
        let changes = |on_schema_change| {
            Fill::Changes(Changes {
                view: false,
                input: Address {
                    database: "db".into(),
                    table: "history".into(),
                },
                on_schema_change,
            })
        };
        // Readers of managed slots infer their format, so their saved map
        // is empty even for a product. In particular, keep the following key.
        for (fill, key, json) in [
            (Fill::Unmanaged, None, BTreeMap::new()),
            (Fill::Unmanaged, key.clone(), BTreeMap::new()),
            (writer, None, BTreeMap::new()),
            (Fill::Unmanaged, key, formats),
            (changes(SchemaPolicy::Compatible), None, BTreeMap::new()),
            (changes(SchemaPolicy::Stop), None, BTreeMap::new()),
        ] {
            let rep = Representation {
                domain: BindingCell(CellNameKey::object("shop", "Item")),
                selection: BindingCell(CellNameKey::object("shop", "selection")),
                row: None,
                slots: None,
                optional: false,
                max_lag: Some(5),
                fill,
                scope: Default::default(),
                storage: Storage::Table(TableStorage {
                    database: "db".into(),
                    table: "sales".into(),
                    key: key.clone(),
                    json: json.clone(),
                }),
                name: "shop.Items".into(),
                unused: vec!["tag".into()],
                row_inverse: vec![],
            };
            let encoded = encode(&rep).unwrap();
            let recovered: Representation = decode(&encoded).unwrap();
            let bytes = crate::canonical::key(&rep).unwrap();
            assert_eq!(crate::canonical::key(&recovered).unwrap(), bytes);
            assert!(encoded.len() < bytes.len());
            let operation = Operation::ImplementationRepresentation {
                binding: rep.name.clone(),
                storage: rep.storage,
                scope: rep.scope,
                name: rep.name,
                unused: rep.unused,
                optional: false,
                max_lag: rep.max_lag,
                fill: rep.fill,
            };
            let row = encode(&operation).unwrap();
            for key in ["operation", "literals", "storage", "max_lag"] {
                assert!(!row.windows(key.len()).any(|part| part == key.as_bytes()));
            }
            assert_eq!(decode::<Operation>(&row).unwrap(), operation);
        }
    }

    #[test]
    fn callable_defaults_distinguish_omission_from_explicit_null() {
        let callable = serde_json::from_value(serde_json::json!({
            "path": "api.lua", "line": 1, "last": 3,
            "parameters": ["a", "b"], "vararg": false,
            "documentation": {"parameters": {
                "a": {"optional": true},
                "b": {"default": null, "optional": true}
            }}
        }))
        .unwrap();
        let module = ModuleRecord {
            callables: BTreeMap::from([("make".into(), callable)]),
            output: Some(ModuleOutput::Symbolic {
                input: CellInput::Cell(CellId::fixture("selected")),
                shape: LogicalShape::Dimension,
                view: None,
                construction: None,
            }),
            ..Default::default()
        };
        let row = encode(&module).unwrap();
        let decoded: ModuleRecord = decode(&row).unwrap();
        assert!(decoded == module);
    }
    #[test]
    fn numbered_expression_fields_preserve_wire_keys_and_nested_user_records() {
        use crate::{
            datum::Datum,
            formula::{Expression, ExpressionKind, Metadata},
            semantic_plan::Expr,
        };
        let literal = |value| {
            Expr::Node(Box::new(Expression {
                kind: ExpressionKind::Literal { value },
                meta: Metadata::default(),
            }))
        };
        let original = literal(Datum::Integer(5));
        let before = b"\x81\xa4Node\x82\xa3tag\xa7literal\xa5value\x05";
        assert_eq!(crate::canonical::key(&original).unwrap(), before);
        let restored: Expr = rmp_serde::from_slice(before).unwrap();
        assert_eq!(crate::canonical::key(&restored).unwrap(), before);

        let input = Expr::Node(Box::new(Expression {
            kind: ExpressionKind::Call {
                name: "test".into(),
                arguments: vec![
                    original,
                    literal(Datum::Record(BTreeMap::from([
                        ("tag".into(), Datum::String("literal".into())),
                        ("unknown".into(), Datum::Integer(42)),
                    ]))),
                ],
            },
            meta: Metadata {
                dimension_filter: Some(literal(Datum::Boolean(false))),
                ordered_case: true,
                ..Default::default()
            },
        }));
        let row = encode(&input).unwrap();
        let contains = |key: &str| row.windows(key.len()).any(|part| part == key.as_bytes());
        assert!(contains("tag") && contains("unknown"));
        for key in [
            "name",
            "arguments",
            "dimension_filter",
            "ordered_case",
            "value",
        ] {
            assert!(!contains(key));
        }
        let decoded: Expr = decode(&row).unwrap();
        assert_eq!(
            crate::canonical::key(&decoded).unwrap(),
            crate::canonical::key(&input).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&decoded).unwrap(),
            serde_json::to_value(&input).unwrap()
        );
    }
}
