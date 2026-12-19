//! Each administrative transition compares the exact previous journal body.
use super::{checks::Checked, schedule::Observation};
use crate::{
    connectors::snowflake::publish::{Generation, Input},
    release::Opened,
    server::{deploy::snowflake::Queue, Build, Result},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use typeql_protocol::refresh::RefreshPlan;

const VERSION: u32 = 1;

#[test]
#[ignore = "manual timing of a control record with a synthetic PR history"]
fn measure_completed_deployments() {
    use std::{hint::black_box, time::Instant};
    for count in [10, 1_000, 10_000] {
        let mut record = Record::new("bench");
        record.queue = Queue::completed_history(count);
        let encoded = record.encode().unwrap();
        let mut samples = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let decoded = Record::parse(black_box(&encoded), "bench").unwrap();
            assert!(decoded.queue.current().is_none());
            let output = black_box(decoded.encode().unwrap());
            samples.push(start.elapsed());
            assert_eq!(encoded, output);
        }
        samples.sort_unstable();
        eprintln!(
            "completed={count} bytes={} median_decode_front_encode_us={}",
            encoded.len(),
            samples[2].as_micros()
        );
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub version: u32,
    /// Fingerprint of the project, both scopes and the dedicated schema.
    pub context: String,
    /// Absent in pre-queue journals. Once enabled, every replica must
    /// check pending keys, including on synchronous requests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publish_queue: bool,
    pub installation: String,
    /// A report-only release may keep the active writer generation.
    pub generation: String,
    /// Trusted main build, pinned until the first verified open.
    pub pinned: Option<Build>,
    pub inputs: BTreeMap<String, Input>,
    pub queue: Queue,
    pub used: Vec<Generation>,
    pub predecessors: Vec<String>,
    pub owners: BTreeMap<String, String>,
    pub tasks: BTreeMap<String, Observation>,
    pub candidate_check: Option<Checked>,
    pub opening: Option<Checked>,
    pub active: Option<Opened>,
    /// A dispatched write that the committed archive has not settled yet.
    pub operation: Option<Operation>,
    pub completed: Option<Outcome>,
    pub revoked: Option<Outcome>,
    pub checks: Option<Checked>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Operation {
    pub generation: String,
    pub revision: u64,
    /// Names this dispatch in the executor fence.
    pub attempt: String,
    pub build: Build,
    pub plan: RefreshPlan,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Outcome {
    pub attempt: String,
    pub target: String,
    pub generation: String,
    pub build_id: String,
    pub plan_id: String,
    pub at: u64,
}

fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn is_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

impl Operation {
    pub fn new(build: &Build, generation: &str, revision: u64, plan: &RefreshPlan) -> Self {
        Self {
            generation: generation.into(),
            revision,
            attempt: id(),
            build: build.clone(),
            plan: plan.clone(),
        }
    }

    pub fn outcome(&self, at: u64) -> Outcome {
        Outcome {
            attempt: self.attempt.clone(),
            target: self.plan.definition.target.clone(),
            generation: self.generation.clone(),
            build_id: self.build.build_id.clone(),
            plan_id: self.plan.plan_id.clone(),
            at,
        }
    }
}

impl Record {
    pub fn new(context: &str) -> Self {
        Self {
            version: VERSION,
            context: context.into(),
            publish_queue: false,
            installation: id(),
            generation: id(),
            pinned: None,
            inputs: BTreeMap::new(),
            queue: Queue::default(),
            used: Vec::new(),
            predecessors: Vec::new(),
            owners: BTreeMap::new(),
            tasks: BTreeMap::new(),
            candidate_check: None,
            opening: None,
            active: None,
            operation: None,
            completed: None,
            revoked: None,
            checks: None,
        }
    }

    /// Refuse a journal of another project, schema or protocol version, and
    /// every combination of states that no transition can produce.
    pub fn parse(journal: &str, context: &str) -> Result<Self> {
        let record: Self =
            serde_json::from_str(journal).map_err(|_| "server: malformed Snowflake journal")?;
        let current = record.current();
        let consistent = !(record.active.is_some() && record.pinned.is_some())
            && record
                .operation
                .as_ref()
                .is_none_or(|o| is_id(&o.attempt) && o.revision > 0)
            && record
                .active
                .as_ref()
                .is_none_or(|o| o.generation == record.generation && is_id(&o.manifest.release))
            && record.used.iter().all(|slot| is_id(&slot.generation))
            && record
                .queue
                .candidate()
                .is_none_or(|c| is_id(&c.generation) && record.active.is_some());
        if record.version != VERSION
            || record.context != context
            || !is_id(&record.installation)
            || !is_id(&record.generation)
            || !consistent
        {
            return Err("server: Snowflake journal of another installation or inconsistent".into());
        }
        if let Some(build) = current {
            build.validate()?;
        }
        Ok(record)
    }

    pub fn encode(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| e.to_string())
    }

    /// The build every write of the generation belongs to.
    pub fn current(&self) -> Option<&Build> {
        self.active
            .as_ref()
            .map(|a| &a.build)
            .or(self.pinned.as_ref())
    }
}
