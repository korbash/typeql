//! Flattened expressions have a variable field set selected by the operator.
//! Keep the field list with the declarations, including their overlap (e.g.
//! name, plan). Convert identifiers only at the map boundary so duplicate
//! fields, precedence and validation follow Expression's usual reader.
use super::{Expression, KIND_FIELDS, METADATA_FIELDS};
use serde::{
    de::{
        self, value::MapAccessDeserializer, DeserializeSeed, IntoDeserializer, MapAccess, Visitor,
    },
    Deserialize, Deserializer,
};
use std::borrow::Cow;

fn fields() -> impl Iterator<Item = &'static str> {
    KIND_FIELDS.iter().chain(METADATA_FIELDS).copied()
}

pub(crate) fn index(name: &str) -> Option<usize> {
    fields().position(|field| field == name)
}

// Only the engine's Expr::Node accepts numbered fields. The public Expression
// format continues to require its original keys.
pub(crate) fn node<'de, E, P, S, D>(de: D) -> Result<Box<Expression<E, P, S>>, D::Error>
where
    E: Deserialize<'de>,
    P: Deserialize<'de>,
    S: Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct Read<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Read<T> {
        type Value = T;

        fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
            out.write_str("a flattened expression")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(Named(map)))
        }
    }

    de.deserialize_map(Read(std::marker::PhantomData))
}

struct Named<M>(M);

impl<'de, M: MapAccess<'de>> MapAccess<'de> for Named<M> {
    type Error = M::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, M::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Key<'a> {
            Index(usize),
            Name(#[serde(borrow)] Cow<'a, str>),
        }
        let name = match self.0.next_key::<Key<'de>>()? {
            Some(Key::Index(index)) => Cow::Borrowed(
                fields()
                    .nth(index)
                    .ok_or_else(|| de::Error::custom("unknown expression field index"))?,
            ),
            Some(Key::Name(name)) => name,
            None => return Ok(None),
        };
        match name {
            Cow::Borrowed(name) => seed.deserialize(name.into_deserializer()),
            Cow::Owned(name) => seed.deserialize(name.into_deserializer()),
        }
        .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, M::Error> {
        self.0.next_value_seed(seed)
    }
}
