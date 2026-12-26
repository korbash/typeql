//! Loader HTTP v1. The server derives physical addresses, proof of
//! validation and publication time. None of those are loader-supplied.
use super::Batch;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PublishRequest {
    pub source: String,
    pub generation: String,
    pub batch_id: u64,
    #[serde(default)]
    pub breaking: bool,
    /// Rows of the input table with this batch number, possibly none.
    pub rows: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum PublishReply {
    Published {
        source: String,
        generation: String,
        batch_id: u64,
        breaking: bool,
        rows: u64,
        published_at: String,
    },
    PredecessorNotAccepted {
        reason: PublishReason,
        source: String,
        generation: String,
        batch_id: u64,
        predecessor_batch_id: u64,
        examined: bool,
    },
    PreviousAttemptUnresolved {
        reason: PublishReason,
        source: String,
        generation: String,
        batch_id: u64,
        retry_after_seconds: u64,
        examined: bool,
    },
    Rejected {
        reason: PublishReason,
        source: String,
        generation: String,
        batch_id: u64,
        violations: Vec<Violation>,
    },
    Conflict,
    Invalid,
    Forbidden,
    Unavailable,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Violation {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<serde_json::Value>,
    /// The first column or document path that does not fit the declarations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PublishReason {
    Rejected,
    PredecessorNotAccepted,
    PreviousAttemptUnresolved,
}

impl PublishRequest {
    pub fn missing_predecessor(&self) -> PublishReply {
        PublishReply::PredecessorNotAccepted {
            reason: PublishReason::PredecessorNotAccepted,
            source: self.source.clone(),
            generation: self.generation.clone(),
            batch_id: self.batch_id,
            predecessor_batch_id: self.batch_id - 1,
            examined: false,
        }
    }

    pub fn unresolved(&self, retry_after_seconds: u64) -> PublishReply {
        PublishReply::PreviousAttemptUnresolved {
            reason: PublishReason::PreviousAttemptUnresolved,
            source: self.source.clone(),
            generation: self.generation.clone(),
            batch_id: self.batch_id,
            retry_after_seconds,
            examined: false,
        }
    }

    /// Serde's generic struct decoder also accepts a positional sequence.
    /// Require named JSON objects and decode the original bytes to catch duplicate fields.
    pub fn parse(body: &[u8]) -> Option<Self> {
        let request: Self = serde_json::from_slice(body).ok()?;
        let shape: serde_json::Value = serde_json::from_slice(body).ok()?;
        (shape.is_object() && request.valid()).then_some(request)
    }

    pub fn valid(&self) -> bool {
        let positive = 1..=i64::MAX as u64;
        [&self.source, &self.generation]
            .iter()
            .all(|s| !s.trim().is_empty() && !s.contains(char::is_control))
            && positive.contains(&self.batch_id)
            && self.rows <= i64::MAX as u64
    }

    pub fn rejected(&self, violation: Violation) -> PublishReply {
        PublishReply::Rejected {
            reason: PublishReason::Rejected,
            source: self.source.clone(),
            generation: self.generation.clone(),
            batch_id: self.batch_id,
            violations: vec![violation],
        }
    }

    /// The replay path and the initial acknowledgement must agree on every
    /// request field, including the row count of an empty batch.
    pub fn published(&self, batch: &Batch, published_at: String) -> Result<PublishReply, String> {
        if !self.valid()
            || self.batch_id != batch.batch_id
            || self.breaking != batch.breaking
            || self.rows != batch.rows
        {
            return Err("registered batch differs from the publication request".into());
        }
        Ok(PublishReply::Published {
            source: self.source.clone(),
            generation: self.generation.clone(),
            batch_id: batch.batch_id,
            breaking: batch.breaking,
            rows: batch.rows,
            published_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_json_with_a_plain_row_count() {
        let input =
            r#"{"source":"raw.USERS","generation":"initial","batch_id":42,"rows":1532}"#;
        let request = PublishRequest::parse(input.as_bytes()).unwrap();
        assert!(!request.breaking);
        for (from, to) in [
            (r#""source""#, r#""sql":"select 1","source""#),
            (r#""source""#, r#""source":"foo","source""#),
            (r#""batch_id":42"#, r#""batch_id":0"#),
            (r#""rows":1532"#, r#""rows":1532,"table":"LIVE""#),
            (r#","rows":1532"#, ""),
            (input, r#"["raw.USERS","initial",42,false,1532]"#),
            ("1532", "1.5"),
            ("1532", "-1"),
            ("1532", "null"),
            ("1532", "9223372036854775808"),
        ] {
            assert!(
                PublishRequest::parse(input.replace(from, to).as_bytes()).is_none(),
                "{to}"
            );
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct PairConflict {
    pub pair_conflict: u8,
    pub source: String,
    pub new_id: Vec<serde_json::Value>,
    pub new_revision: serde_json::Value,
    pub old_batch: u64,
    pub old_version: i64,
    pub new_batch: u64,
    pub new_version: i64,
}
impl PairConflict {
    pub fn violation(self) -> Violation {
        Violation{error:format!("{} repeated history pair id={} revision={} old_batch={} old_version={} new_batch={} new_version={}",self.source,serde_json::Value::Array(self.new_id.clone()),self.new_revision,self.old_batch,self.old_version,self.new_batch,self.new_version), id:Some(self.new_id),revision:Some(self.new_revision), version:Some(self.new_version),..Default::default()}
    }
}
