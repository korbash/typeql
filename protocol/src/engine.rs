//! Versioned engine IPC. Frames contain ordered batches on a private channel.
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub const VERSION: u32 = 5;

pub fn decode<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    let mut input = rmp_serde::Deserializer::from_read_ref(body);
    let value = T::deserialize(&mut input).map_err(|error| error.to_string())?;
    match serde::de::IgnoredAny::deserialize(&mut input) {
        Err(rmp_serde::decode::Error::InvalidMarkerRead(error))
            if error.kind() == std::io::ErrorKind::UnexpectedEof =>
        {
            Ok(value)
        }
        _ => Err("trailing engine packet data".into()),
    }
}

pub fn encode(value: &impl Serialize) -> Result<Vec<u8>, String> {
    rmp_serde::to_vec_named(value).map_err(|error| error.to_string())
}

pub fn write(output: &mut impl std::io::Write, value: &impl Serialize) -> Result<(), String> {
    let body = encode(value)?;
    crate::protocol::write_body(output, &body)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub session: u64,
    pub engine: u64,
    /// Ordered write without a wire reply. Its execution is still awaited by
    /// the owner before completing the batch.
    #[serde(default)]
    pub notification: bool,
    pub call: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub code: String,
    pub message: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub ok: bool,
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
    pub host_ns: u64,
}
impl Reply {
    pub fn value(value: Value, host_ns: u64) -> Self {
        Self {
            ok: true,
            value,
            error: None,
            host_ns,
        }
    }
    pub fn failure(code: impl Into<String>, message: impl Into<String>, host_ns: u64) -> Self {
        Self {
            ok: false,
            value: Value::Null,
            error: Some(Failure {
                code: code.into(),
                message: message.into(),
            }),
            host_ns,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messagepack_preserves_order_empty_containers_null_false_and_coded_failures() {
        let replies = vec![
            Reply::value(
                serde_json::json!({"null":null,"false":false,"array":[],"object":{},"text":"привет\n\""}),
                17,
            ),
            Reply::failure("resource-limit", "limit", 23),
        ];
        let mut bytes = Vec::new();
        write(&mut bytes, &replies).unwrap();
        let decoded: Vec<Reply> = crate::protocol::read_frame_with(&mut bytes.as_slice(), decode)
            .unwrap()
            .unwrap();
        assert_eq!(decoded[0].value, replies[0].value);
        assert_eq!(decoded[0].host_ns, 17);
        assert_eq!(decoded[1].error.as_ref().unwrap().code, "resource-limit");
        let mut body = rmp_serde::to_vec_named(&replies).unwrap();
        body.push(0);
        assert!(decode::<Vec<Reply>>(&body).is_err());
    }
}
