//! Bind a delivery to its managed head and the current writer fence.
use super::*;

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

pub(in super::super) fn draft(db: &Db, plan: &RefreshPlan) -> Result<Option<RefreshReceipt>> {
    let d = &plan.definition;
    let input = d.input.as_ref().ok_or("missing history input")?;
    if !plan.reads.contains(input) {
        return Err("server: missing checked Snowflake input".into());
    }
    let head = accepted_head(db, d)?;
    state::verify_layout(db, plan, head.as_ref().map(|r| &r.definition))?;

    Ok(head)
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
