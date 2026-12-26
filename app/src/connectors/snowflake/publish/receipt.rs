//! Immutable proof for idempotent acknowledgement of an accepted batch.
use super::*;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Confirmation {
    pub(in super::super) input: Input,
    pub(in super::super) batch: Batch,
}

impl Confirmation {
    pub(in super::super) fn verify(&self, db: &Db, source: &str, generation: &str) -> Result<()> {
        if !self.input.valid(db)
            || self.input.generation != generation
            || self.input.address.scan() != source
            || !self.batch.belongs_to(&self.input.address)
        {
            return Err(PublishError::Conflict.into());
        }
        Ok(())
    }
}
