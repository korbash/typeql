//! A managed ticket owns the durable admission. If saving the GitHub
//! acknowledgement fails, the same queued ticket can supply it on retry.
use super::{client, Admission, Config, GitHub, Phase, Proposal, Remote, Report, Result};
use crate::server::deploy::Target;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const CHANGED: &str = "deploy: staged PR, approval, base or SDK changed";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::server::deploy) struct Stage {
    admission: Admission,
    sdk: String,
    previous: Option<u64>,
}

impl Stage {
    pub(in crate::server::deploy) fn for_target(&self, target: &Target<'_>) -> bool {
        self.admission.head == target.head && self.sdk == target.sdk
    }

    pub(in crate::server::deploy) fn matches(&self, p: &Proposal) -> bool {
        self.admission.base == p.base.commit
            && self.admission.head == p.head
            && self.admission.test == p.merge.commit
            && self.sdk == p.merge.sdk
    }
}

pub(in crate::server) fn queue_stage(
    config: &Config,
    target: &Target<'_>,
    front: Option<&Report>,
    enqueue: impl FnOnce(Report) -> Result<i64>,
) -> Result<()> {
    client(config)?.queue_stage(target, front, enqueue)
}

impl<A: Remote> GitHub<'_, A> {
    pub(super) fn resume_stage(&self, report: &Report) -> Result<Value> {
        let stage = report
            .stage
            .as_ref()
            .filter(|_| report.phase == Phase::Queued)
            .ok_or("deploy: finish the pending Helm release before selecting another")?;
        if self.main()?.commit != stage.admission.base {
            return Err(CHANGED.into());
        }
        // Even a withdrawn PR needs its original Job to record rejection.
        // The driver must recheck the live approval before preparing anything.
        let lock = self.model_lock(&stage.admission.tree)?.ok_or(CHANGED)?;
        if lock["revision"] != stage.sdk {
            return Err(CHANGED.into());
        }
        Ok(json!({"number":report.number,"head":stage.admission.head,"lock":lock}))
    }

    pub(super) fn queue_stage(
        &self,
        target: &Target<'_>,
        front: Option<&Report>,
        enqueue: impl FnOnce(Report) -> Result<i64>,
    ) -> Result<()> {
        let n = target.number;
        if let Some(report) = front {
            target.check(report)?;
            // Older tickets and work past Queued use normal driver recovery.
            let Some(pin) = report
                .stage
                .as_ref()
                .filter(|_| report.phase == Phase::Queued)
            else {
                return Ok(());
            };
            return self.control(|s| {
                let prior = s.admitted.get(&n).copied();
                if pin.admission.base != s.main()?.commit
                    || (prior != pin.previous && prior != Some(pin.admission.request))
                {
                    return Err(CHANGED.into());
                }
                s.admitted.insert(n, pin.admission.request);
                Ok(())
            });
        }
        let admission = self
            .admission(&self.pull(n)?)?
            .filter(|a| a.head == target.head)
            .ok_or(CHANGED)?;
        if admission.base != self.main()?.commit
            || self.model_lock(&admission.tree)?.ok_or(CHANGED)?["revision"] != target.sdk
        {
            return Err(CHANGED.into());
        }
        let request = admission.request;
        self.control(|s| {
            let previous = s.admitted.get(&n).copied();
            if previous == Some(request) || s.main()?.commit != admission.base {
                return Err(CHANGED.into());
            }
            let mut report = Report::queued(n);
            report.stage = Some(Stage {
                admission,
                sdk: target.sdk.to_owned(),
                previous,
            });
            // Only a conditional, empty-front insert here. No GitHub RPC
            // while the driver's journal transaction is held.
            enqueue(report)?;
            s.admitted.insert(n, request);
            Ok(())
        })
    }
}
