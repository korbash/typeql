//! Metadata for checking one delivery. Unlike refresh this takes no new
//! position and consumes no batches. All observations are fenced by REV.
use super::*;

/// Managed positions taken on the current REV. A reference can require
/// checking for a collision with a published but not yet applied change.
pub(in super::super) struct Draft {
    pub(in super::super) accepted: u64,
    pub(in super::super) peers: BTreeMap<Address, u64>,
}

fn position(receipt: &RefreshReceipt) -> Result<u64> {
    let [position] = receipt.positions.as_slice() else {
        return Err("refresh: expected one raw history position".into());
    };
    if Some(&position.address) != receipt.definition.input.as_ref()
        || position.generation != fingerprint(&position.address)
        || position.version == 0
    {
        return Err("refresh: stale draft source generation".into());
    }
    Ok(position.version)
}

/// The immutable target contains the prefix through its single raw position.
/// A release must have completed its definition migration before serving
/// loader requests. Never attempt a migration against only the draft keys.
pub(in super::super) fn accepted_head(db: &Db, d: &Definition) -> Result<Option<RefreshReceipt>> {
    if !db.coordinated || !db.serialized || d.history.is_none() || d.input.is_none() {
        return Err("server: uncoordinated or incomplete Snowflake inputs".into());
    }
    let head = archive::head(db, &d.address, Some(&d.target))?;
    if let Some(run) = &head {
        position(&run.receipt)?;
        if run.receipt.definition != *d {
            return Err("refresh: stale draft contract".into());
        }
    }
    Ok(head.map(|run| run.receipt))
}

pub(in super::super) fn draft(db: &Db, plan: &RefreshPlan) -> Result<Draft> {
    let d = &plan.definition;
    let input = d.input.as_ref().ok_or("missing history input")?;
    if !plan.reads.contains(input) {
        return Err("server: missing checked Snowflake input".into());
    }
    let head = accepted_head(db, d)?;
    let accepted = head
        .as_ref()
        .map_or(0, |receipt| receipt.positions[0].version);
    state::verify_layout(db, d, head.as_ref().map(|r| &r.definition))?;

    // Reference checks use the same managed cuts as refresh. The pending
    // tail of another input cannot supply a missing fact.
    let mut peers = BTreeMap::new();
    for address in plan.reads.iter().filter(|a| *a != input) {
        if !plan.check_reads.iter().any(|(check, _)| check == address) {
            return Err("refresh: unexpected draft dependency".into());
        }
        let expected = plan
            .check_definitions
            .iter()
            .find(|f| f.address == *address);
        let source = archive::head(db, address, expected.map(|f| f.target.as_str()))?;
        match (expected, source) {
            (Some(def), Some(run)) => {
                let r = &run.receipt;
                if *def != r.definition
                    && !def.same_check_layout(&r.definition, r.counters.rows_after)
                {
                    return Err("refresh: stale Snowflake integrity input".into());
                }
                state::verify_layout(db, &r.definition, Some(&r.definition))?;
                if def.history.is_some() {
                    peers.insert(address.clone(), position(r)?);
                }
            }
            (Some(def), None) => {
                state::verify_layout(db, def, None)?;
                if def.history.is_some() {
                    peers.insert(address.clone(), 0);
                }
            }
            (None, None) => {
                if !state::exists(db, address)?
                    || state::exists(db, &state::companion(address, "_CHANGES"))?
                {
                    return Err("refresh: unavailable integrity input".into());
                }
            }
            (None, Some(_)) => return Err("refresh: ordinary check hides managed input".into()),
        }
    }
    Ok(Draft { accepted, peers })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_reads_only_one_archived_head_in_the_selected_generation() {
        let (plan, receipt) = super::super::tests::publication();
        let address = plan.definition.address.clone();
        let row: Vec<_> = [
            "42".to_string(),
            plan.definition.target.clone(),
            "DB.DWH.Sales".into(),
            "gen".into(),
            "1".into(),
            plan.plan_id.clone(),
            serde_json::to_string(&plan).unwrap(),
            serde_json::to_string(&receipt).unwrap(),
            "1".into(),
            "a".repeat(64),
        ]
        .into_iter()
        .map(Some)
        .collect();
        let db = Db::mock(
            receipt.scope,
            Box::new(move |sql| {
                assert!(sql.contains(r#"FROM "DB"."candidate"."_TQ_RUNS" WHERE "#));
                assert!(sql.contains("QUALIFY REV = MAX(REV) OVER ()"));
                if sql.contains("other") {
                    return Ok(vec![row.clone(), row.clone()]);
                }
                Ok(vec![row.clone()])
            }),
        )
        .with_runs_schema(Some("candidate"))
        .unwrap();
        assert!(archive::head(&db, &address, None).unwrap().is_some());
        assert!(archive::head(&db, &address, Some("incorrect")).is_err());
        assert!(archive::head(&db, &address, Some("other")).is_err());
    }
}
