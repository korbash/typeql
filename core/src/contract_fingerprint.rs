//! Persistent fingerprints shared with consumers.
//!
//! These formats predate the split from redb. Preserve the existing
//! discriminants (including unprefixed inputs), tuple shapes, omitted defaults
//! and named MessagePack payloads byte for byte. A new format needs its own
//! version and a migration of stored evidence before it can replace these.
//! Refresh protocol envelopes have their own JSON digest in typeql-protocol.
use crate::CoreError;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn named(value: &impl Serialize) -> Result<Vec<u8>, CoreError> {
    rmp_serde::to_vec_named(value)
        .map_err(|error| CoreError::Internal(format!("contract fingerprint: {error}")))
}

fn digest(value: &impl Serialize) -> Result<String, CoreError> {
    Ok(format!("{:x}", Sha256::digest(named(value)?)))
}

pub(crate) fn refresh_v1(value: &impl Serialize) -> Result<String, CoreError> {
    digest(&("refresh_v1", value))
}

pub(crate) fn data_test_v1(value: &impl Serialize) -> Result<String, CoreError> {
    digest(&("data_test_v1", value))
}

pub(crate) fn saved_build_v1(
    engine: &str,
    layout: &str,
    sources: &BTreeMap<PathBuf, String>,
) -> Result<String, CoreError> {
    digest(&("saved_build_v1", engine, layout, sources))
}

/// Jobs, completed runs and verification evidence are already versioned
/// by the enclosing protocol. They have never included an extra prefix.
pub(crate) fn statistics(value: &impl Serialize) -> String {
    digest(value).expect("serializable statistics evidence")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::bindings::Storage;

    #[test]
    fn published_row_checks_remain_recognizable() {
        let storage = Storage::Table(crate::storage::bindings::TableStorage {
            database: "db".into(),
            table: "items".into(),
            key: Some(vec!["id".into()]),
            json: Default::default(),
        });
        assert_eq!(
            crate::data_tests::fingerprint(&("row_key", "shop.Items", &storage)).unwrap(),
            "499cfd46351dfd1f8beba3ae32b3bcdddf165dacf06dc96abc46676cf3e91bfd"
        );
    }

    #[test]
    fn saved_build_and_statistics_keep_original_envelopes() {
        let files = BTreeMap::from([("app.lua".into(), "text".into())]);
        assert_eq!(
            saved_build_v1("test-engine", "layout", &files).unwrap(),
            "59a97cddfa7fd00d7ca8a4e9dd145ca56dac4158a997010fb88de69d501227aa"
        );
        let job = crate::statistics::Job {
            id: "job".into(),
            sql: "SELECT 1".into(),
            parameters: Vec::new(),
            inputs: BTreeMap::from([("db.items".into(), "hash".into())]),
            columns: Vec::new(),
        };
        assert_eq!(
            job.fingerprint(),
            "f4ef7316ef64c892d1c3f8609b02d0783aa6c30155fcbab7e97e9648ce7e2bd6"
        );
    }
}
