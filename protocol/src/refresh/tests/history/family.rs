use super::*;

fn family() -> Definition {
    let (plan, _) = history(0);
    let mut d = plan.definition;
    let h = d.history.as_mut().unwrap();
    h.family = true;
    h.branches.remove(&DELETED);
    h.branch_formulas.remove(&DELETED);
    for slot in &mut d.slots {
        if slot.name == h.version || slot.name == "VALUE" {
            slot.nullable = false;
        }
    }
    d.validate().unwrap();
    d
}

#[test]
fn family_labels_include_explicit_deletions_and_distinct_error_formats() {
    let mut d = family();
    let mut missing = d.clone();
    missing
        .slots
        .iter_mut()
        .find(|s| s.name == "V")
        .unwrap()
        .nullable = true;
    assert!(missing.validate().is_err());

    for label in [DELETED, -2, -7] {
        let h = d.history.as_mut().unwrap();
        h.branches
            .insert(label, BTreeMap::from([("VALUE".into(), false)]));
        h.branch_formulas.insert(
            label,
            BTreeMap::from([("VALUE".into(), format!("value{label}"))]),
        );
    }
    d.validate().unwrap();
    for label in [0, -8] {
        let mut bad = d.clone();
        let h = bad.history.as_mut().unwrap();
        h.branches.insert(label, BTreeMap::new());
        h.branch_formulas.insert(label, BTreeMap::new());
        // A non-null column cannot be supplied by an empty format.
        assert!(bad.validate().is_err());
        bad.slots
            .iter_mut()
            .find(|s| s.name == "VALUE")
            .unwrap()
            .nullable = true;
        assert_eq!(bad.validate().is_ok(), label != 0);
    }
    let h = d.history.as_mut().unwrap();
    h.branches.get_mut(&1).unwrap().insert("VALUE".into(), true);
    assert!(d.validate().is_err());
    d.slots
        .iter_mut()
        .find(|s| s.name == "VALUE")
        .unwrap()
        .nullable = true;
    d.validate().unwrap();
    d.history
        .as_mut()
        .unwrap()
        .branches
        .get_mut(&DELETED)
        .unwrap()
        .insert("VALUE".into(), true);
    assert!(d.validate().is_err());
}

#[test]
fn families_seal_valid_reference_targets_and_keep_legacy_receipts_distinct() {
    let (plan, _) = history(0);
    let mut old = plan.definition;
    let wire = serde_json::to_value(&old).unwrap();
    assert!(wire["history"].get("family").is_none());
    assert!(wire["history"].get("targets").is_none());
    assert_eq!(serde_json::from_value::<Definition>(wire).unwrap(), old);
    let mut next = old.clone();
    next.history.as_mut().unwrap().family = true;
    assert!(!next.preserves_history(&old));
    assert!(!next.rereads(&old));
    let mut d = family();
    let h = d.history.as_ref().unwrap();
    let target = HistoryTarget {
        address: d.address.clone(),
        key: h.key.clone(),
        identity: h.identity.clone(),
    };
    old.history.as_mut().unwrap().targets.push(target.clone());
    assert!(old.validate().is_err());
    let before = fingerprint(&d);
    d.history.as_mut().unwrap().targets.push(target.clone());
    d.validate().unwrap();
    assert_ne!(before, fingerprint(&d));
    let wire = serde_json::to_vec(&d).unwrap();
    assert_eq!(serde_json::from_slice::<Definition>(&wire).unwrap(), d);
    for edit in [
        (|t: &mut HistoryTarget| t.address.database.clear()) as fn(&mut HistoryTarget),
        |t| t.address.table = " ".into(),
        |t| t.address = address("elsewhere"),
        |t| t.identity.clear(),
        |t| t.identity = "other".into(),
        |t| t.key.clear(),
        |t| t.key.push(t.key[0].clone()),
    ] {
        let mut bad = d.clone();
        edit(&mut bad.history.as_mut().unwrap().targets[0]);
        assert!(bad.validate().is_err());
    }
    let other = HistoryTarget {
        address: address("other"),
        key: vec![],
        identity: "unit".into(),
    };
    d.history.as_mut().unwrap().targets.push(other.clone());
    d.validate().unwrap();
    for (table, identity) in [("other", "different"), ("another", "unit")] {
        let mut bad = d.clone();
        bad.history.as_mut().unwrap().targets.push(HistoryTarget {
            address: address(table),
            key: vec![],
            identity: identity.into(),
        });
        assert!(bad.validate().is_err());
    }
}
