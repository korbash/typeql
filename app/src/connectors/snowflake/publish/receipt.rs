//! Immutable proof for idempotent acknowledgement of an accepted batch.
use super::*;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Confirmation {
    pub(super) input: Input,
    pub(in super::super) batch: HistoryBatch,
    pub(in super::super) formats: BTreeMap<u64, HistorySchema>,
}

impl Confirmation {
    pub(in super::super) fn read(db: &Db, body: &str) -> Result<Self> {
        let mut saved: Self = serde_json::from_str(body)?;
        if db.trusted {
            saved.batch.trust_counts();
        }
        Ok(saved)
    }

    pub(in super::super) fn verify(
        &self,
        db: &Db,
        source: &str,
        generation: &str,
        manifest: &HistoryBatch,
    ) -> Result<()> {
        if !self.input.valid(db)
            || self.input.generation != generation
            || self.input.address.scan() != source
            || self.batch != *manifest
            || self.formats.len() != manifest.parts.len()
        {
            return Err(PublishError::Conflict.into());
        }
        let registry = HistoryRegistry {
            trusted: db.trusted,
            batches: vec![manifest.clone()],
            formats: self.formats.clone(),
            ..Default::default()
        };
        validate_batches(
            manifest
                .batch_id
                .checked_sub(1)
                .ok_or("zero published batch")?,
            &registry.summaries(&self.input.address)?,
        )?;
        Ok(())
    }
}
