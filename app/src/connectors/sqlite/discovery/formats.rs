//! SCHEMAS records the supplier's physical layouts independently of the
//! consumer. Attest every physical column here, including unread payload.
//! The protocol checks the mapping against the contract during planning.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Column {
    #[serde(rename = "type")]
    ty: String,
    nullable: bool,
}

// serde_json's ordinary map decoder silently keeps the last duplicate.
pub(super) fn unique<T: serde::de::DeserializeOwned>(
    json: &str,
) -> serde_json::Result<BTreeMap<String, T>> {
    struct Fields<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
            out.write_str("a mapping of delivery columns")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, field)) = map.next_entry()? {
                if fields.insert(name, field).is_some() {
                    return Err(serde::de::Error::custom("duplicate delivery column"));
                }
            }
            Ok(fields)
        }
    }
    use serde::Deserializer;
    let mut decoder = serde_json::Deserializer::from_str(json);
    let fields = decoder.deserialize_map(Fields::<T>(std::marker::PhantomData))?;
    decoder.end()?;
    Ok(fields)
}

pub(super) fn check_layout(
    layout: &str,
    physical: &Physical,
    source: &str,
    version: u64,
) -> Result<()> {
    let layout = unique::<Column>(layout).map_err(|_| "registry: invalid SCHEMAS layout")?;
    if layout.len() != physical.layout.len()
        || !layout.iter().all(|(name, col)| {
            physical
                .layout
                .get(name)
                .is_some_and(|actual| actual.ty == col.ty && actual.nullable == col.nullable)
        })
    {
        return Err(format!(
            "registry: physical layout differs from SCHEMAS for {source} version {version}"
        )
        .into());
    }
    Ok(())
}
