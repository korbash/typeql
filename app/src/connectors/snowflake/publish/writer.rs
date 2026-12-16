//! Write right of TypeQL Server refreshes. A grant names one operation, its
//! sealed bound plan and the pinned writer generation. The standard Execute
//! compares the exact stored state under the shared writer lock before its
//! first write, in the trial and in the commit. Any later transition of the
//! state therefore revokes the grant, including a release switch.
use super::state::{self, transition, Operation, State};
use super::*;
use serde::{Deserialize, Serialize};

/// Proof of a grant. The server keeps it in its own journal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fence {
    /// Revision of the state that granted the operation.
    pub revision: u64,
    pub operation: Operation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefreshError {
    /// The outcome is unknown. Settle it with `end_refresh`.
    Lost,
    /// This call committed nothing. A revoked or superseded grant included.
    Failed(String),
}

impl std::fmt::Display for RefreshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost => f.write_str("Snowflake publication response lost"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for RefreshError {}

pub(super) const REVOKED: &str = "stale: revoked or superseded TypeQL Server writer";
const RELOAD: &str = "server: reload Snowflake state before retry";
const UNKNOWN: &str = "server: cannot confirm Snowflake writer state";

fn id(value: &str) -> bool {
    !value.trim().is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

/// Grant the write right to one operation of the pinned generation. At
/// most one operation is pending. After a lost reply, read `status`.
pub fn begin_refresh(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    operation: &Operation,
) -> std::result::Result<Fence, String> {
    let run = || -> Result<Fence> {
        let db = state::open(scope)?;
        begin(&db, project, rev, next, operation)
    };
    run().map_err(|e| reason(e, RELOAD))
}

pub(super) fn begin(
    db: &Db,
    project: &str,
    rev: u64,
    next: &str,
    operation: &Operation,
) -> Result<Fence> {
    let plan = &operation.plan_id;
    if !id(&operation.id)
        || !id(&operation.generation)
        || plan.len() != 64
        || !plan.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("server: invalid refresh operation".into());
    }
    transition(db, project, rev, |state, _| {
        if state.operation.is_some() {
            return Err("server: settle the pending refresh first".into());
        }
        state.writer(operation)?;
        state.operation = Some(operation.clone());
        state.journal = next.to_owned();
        Ok(())
    })?;
    Ok(Fence {
        revision: rev + 1,
        operation: operation.clone(),
    })
}

/// Run the standard Execute of the bound plan under the grant. Its trial
/// and its commit check the grant under the writer lock before any write.
/// A revoked, switched or superseded grant and a late worker write nothing.
pub fn refresh(
    scope: &AccessScope,
    project: &str,
    fence: &Fence,
    plan: &RefreshPlan,
) -> std::result::Result<RefreshReceipt, RefreshError> {
    let db = state::open(scope)
        .and_then(|db| db.with_runs_schema(fence.operation.runs_schema.as_deref()))
        .map_err(|e| RefreshError::Failed(reason(e, UNKNOWN)))?;
    run(&db, project, fence, plan)
}

pub(super) fn run(
    db: &Db,
    project: &str,
    fence: &Fence,
    plan: &RefreshPlan,
) -> std::result::Result<RefreshReceipt, RefreshError> {
    let guard =
        grant(db, project, fence, plan).map_err(|e| RefreshError::Failed(reason(e, UNKNOWN)))?;
    execute::publish(db, plan, &guard).map_err(|e| {
        if e.is::<execute::Interrupted>() {
            RefreshError::Lost
        } else {
            RefreshError::Failed(reason(e, "refresh: invalid Snowflake refresh metadata"))
        }
    })
}

/// Check the grant against the stored state and render its guard. The
/// guard compares the same stored text again inside the transaction.
fn grant(db: &Db, project: &str, fence: &Fence, plan: &RefreshPlan) -> Result<execute::Guard> {
    let request = AdapterRequest::Execute(plan.clone());
    if validate(&request)? != &db.scope {
        return Err("refresh: Snowflake access scope mismatch".into());
    }
    let op = &fence.operation;
    let (rev, body) = state::read_raw(db, project)?;
    let body = body.ok_or(REVOKED)?;
    let current: State = serde_json::from_str(&body)?;
    current.validate(db, rev)?;
    if plan.plan_id != op.plan_id
        || current.revision != fence.revision
        || current.operation.as_ref() != Some(op)
        || db.runs_schema() != op.runs_schema.as_deref()
        || !current.writer(op)?.owns(db, &plan.definition.address)
    {
        return Err(REVOKED.into());
    }
    Ok(execute::Guard::new(
        format!(
            "SELECT COUNT(*)=1 AND MAX(OWNER_ID)={} AND MAX(BODY)={} FROM _TQ_SERVER",
            lit(&state::owner(db, project)),
            lit(&body)
        ),
        REVOKED,
    ))
}

/// Settle the operation: return its receipt, or prove under the writer lock
/// that none exists, then drop the operation and its grant. This is also the
/// revocation. After a lost reply, read `status` and repeat if still pending.
pub fn end_refresh(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    fence: &Fence,
    plan: &RefreshPlan,
) -> std::result::Result<Option<RefreshReceipt>, String> {
    let run = || -> Result<Option<RefreshReceipt>> {
        let db = state::open(scope)?.with_runs_schema(fence.operation.runs_schema.as_deref())?;
        end(&db, project, rev, next, fence, plan)
    };
    run().map_err(|e| reason(e, RELOAD))
}

pub(super) fn end(
    db: &Db,
    project: &str,
    rev: u64,
    next: &str,
    fence: &Fence,
    plan: &RefreshPlan,
) -> Result<Option<RefreshReceipt>> {
    plan.validate()?;
    if plan.plan_id != fence.operation.plan_id || plan.request.scope.as_ref() != Some(&db.scope) {
        return Err("server: the plan belongs to another operation".into());
    }
    if db.runs_schema() != fence.operation.runs_schema.as_deref() {
        return Err(REVOKED.into());
    }
    let runs = db.runs_table()?;
    let mut receipt = None;
    transition(db, project, rev, |state, p| {
        if state.operation.as_ref() != Some(&fence.operation)
            || state.revision != fence.revision
            || !state
                .writer(&fence.operation)?
                .owns(db, &plan.definition.address)
        {
            return Err("server: no such pending refresh".into());
        }
        // Consult only the authenticated archive. A commit racing this lookup
        // changes REV. Check it before attempting the transaction, then prove
        // the same outcome again while holding the common writer lock.
        receipt = execute::replay(db, plan)?;
        db.verify_revision(rev)?;
        p.require(format!(
            "SELECT COUNT(*)={} FROM {runs} WHERE PLAN_ID={}",
            u8::from(receipt.is_some()),
            lit(&plan.plan_id)
        ));
        state.operation = None;
        state.journal = next.to_owned();
        Ok(())
    })?;
    Ok(receipt)
}

#[cfg(test)]
mod tests;
