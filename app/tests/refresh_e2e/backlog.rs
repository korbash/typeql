use super::{initial, rows, Deal};

#[test]
fn long_registry_reaches_the_last_delivery_without_skipping_empty_batches() {
    let c = initial();
    let before = rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID");
    let deadline = c.preview("BUYER_TOTALS").schedule.unwrap().deadline;
    for id in 2..=1351 {
        c.draft("DEALS", id, id == 513);
        if id % 512 == 0 {
            let accepted = c.run("DEALS_HISTORY", &[]);
            assert_eq!(accepted.receipt.breaking, id == 1024);
            assert_eq!(accepted.position("DEALS"), id);
            assert_eq!(accepted.receipt.counters.inserted, 0);
        }
    }
    c.stage(1352, &[Deal(20, 9, Some(99), "paid")]);
    c.draft("DEALS", 1352, false);
    let accepted = c.run("DEALS_HISTORY", &[]);
    assert_eq!(accepted.position("DEALS"), 1352);
    assert!(!accepted.receipt.breaking);
    assert_eq!(accepted.receipt.counters.inserted, 1);
    assert_eq!(rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"), before);
    assert_eq!(
        c.preview("BUYER_TOTALS").schedule.unwrap().deadline,
        deadline
    );
    c.run("DEALS", &[]);
    c.check_deals();
    let totals = c.run("BUYER_TOTALS", &[]);
    assert!(totals.receipt.breaking);
    c.check_totals();
}
