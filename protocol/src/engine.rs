//! Versioned engine IPC. Frames contain ordered batches on a private channel.
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub const VERSION: u32 = 3;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Json,
    MessagePack,
}
impl Codec {
    // Engine packets are arrays. Their JSON and MessagePack prefixes are
    // disjoint, so framing stays identical for both negotiated encodings.
    pub fn detect(body: &[u8]) -> Self {
        if body
            .first()
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'[')
        {
            Self::Json
        } else {
            Self::MessagePack
        }
    }
    pub fn decode<T: serde::de::DeserializeOwned>(self, body: &[u8]) -> Result<T, String> {
        match self {
            Self::Json => serde_json::from_slice(body).map_err(|e| e.to_string()),
            Self::MessagePack => {
                let mut input = rmp_serde::Deserializer::from_read_ref(body);
                let value = T::deserialize(&mut input).map_err(|e| e.to_string())?;
                match serde::de::IgnoredAny::deserialize(&mut input) {
                    Err(rmp_serde::decode::Error::InvalidMarkerRead(error))
                        if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        Ok(value)
                    }
                    _ => Err("trailing engine packet data".into()),
                }
            }
        }
    }
    pub fn write(
        self,
        output: &mut impl std::io::Write,
        value: &impl Serialize,
    ) -> Result<(), String> {
        let body = match self {
            Self::Json => serde_json::to_vec(value).map_err(|e| e.to_string())?,
            Self::MessagePack => rmp_serde::to_vec_named(value).map_err(|e| e.to_string())?,
        };
        crate::protocol::write_body(output, &body)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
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
pub struct Failure {
    pub code: String,
    pub message: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
    pub host_ns: u64,
    #[serde(default)]
    pub semantic_epoch: u64,
    #[serde(default)]
    pub project_store: u16,
}
impl Reply {
    pub fn value(value: Value, host_ns: u64) -> Self {
        Self {
            ok: true,
            value,
            error: None,
            host_ns,
            semantic_epoch: 0,
            project_store: 0,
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
            semantic_epoch: 0,
            project_store: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_codecs_preserve_order_empty_containers_null_false_and_coded_failures() {
        let replies = vec![
            Reply::value(
                serde_json::json!({"null":null,"false":false,"array":[],"object":{},"text":"привет\n\""}),
                17,
            ),
            Reply::failure("resource-limit", "limit", 23),
        ];
        for codec in [Codec::Json, Codec::MessagePack] {
            let mut bytes = Vec::new();
            codec.write(&mut bytes, &replies).unwrap();
            let decoded: Vec<Reply> =
                crate::protocol::read_frame_with(&mut bytes.as_slice(), |body| {
                    assert_eq!(Codec::detect(body), codec);
                    codec.decode(body)
                })
                .unwrap()
                .unwrap();
            assert_eq!(decoded[0].value, replies[0].value);
            assert_eq!(decoded[0].host_ns, 17);
            assert_eq!(decoded[1].error.as_ref().unwrap().code, "resource-limit");
        }
        let mut body = rmp_serde::to_vec_named(&replies).unwrap();
        body.push(0);
        assert!(Codec::MessagePack.decode::<Vec<Reply>>(&body).is_err());
    }
}
