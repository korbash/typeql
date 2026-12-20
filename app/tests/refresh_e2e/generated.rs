//! A deterministic history for comparing eager and delayed consumers. Override
//! TYPEQL_REFRESH_TEST_SEED to replay a different data distribution.
use super::{
    example,
    fixture::{rows, Case, Deal},
};
use typeql_protocol::refresh::Action;

struct Batch {
    breaking: bool,
    rows: Vec<Deal>,
}

fn history(c: &Case) -> Vec<Batch> {
    let mut seed = std::env::var("TYPEQL_REFRESH_TEST_SEED")
        .map(|s| s.parse::<u64>().expect("unsigned decimal seed"))
        .unwrap_or(20261213);
    c.trace(&format!("TYPEQL_REFRESH_TEST_SEED={seed}"));
    let mut next = |limit: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) % limit) as i64
    };
    let mut data = vec![
        Deal(1, 7, Some(12), "paid"),
        Deal(2, 8, Some(100), "pending"),
        Deal(3, 9, None, "paid"),
        Deal(4, 10, Some(0), "paid"),
    ];
    // One large group, repeated equal measures and several small groups.
    for id in 5..=100 {
        let buyer = if id <= 68 { 7 } else { 10 + next(3) };
        let amount = (next(4) != 0).then(|| next(12) * 10);
        data.push(Deal(id, buyer, amount, "paid"));
    }
    let mut batches = vec![Batch {
        breaking: false,
        rows: data.clone(),
    }];
    // A -> B -> A *across* publications. A slow consumer sees no logical delta.
    for amount in [None, Some(12)] {
        data[0].2 = amount;
        batches.push(Batch {
            breaking: false,
            rows: vec![data[0]],
        });
    }

    data[1].3 = "refunded";
    batches.push(Batch {
        breaking: false,
        rows: data.clone(),
    });
    // A correction changes both the image and the window partition.
    data[0].1 = 8;
    data[1].2 = Some(5);
    data[2].2 = Some(95);
    batches.push(Batch {
        breaking: true,
        rows: data.clone(),
    });
    let mut changes = Vec::new();
    for _ in 0..32 {
        let i = next(data.len() as u64) as usize;
        data[i].2 = (next(4) != 0).then(|| next(201) - 100);
        if data[i].3 == "paid" && next(3) == 0 {
            data[i].3 = "refunded";
        }
        changes.push(data[i]);
    }
    changes.push(Deal(101, 9, None, "paid"));
    batches.push(Batch {
        breaking: false,
        rows: changes,
    });
    batches.push(Batch {
        breaking: true,
        rows: vec![],
    });
    batches
}

const MEASURES: &str = r#"
local stats = User:materialized_as{
    database="dwh", table="USER_STATS", refresh={mode="incremental"}}
stats.ID = User.id.key[1]
stats.TOTAL = Paid.amount:sum{by=Paid.buyer}
stats.N = Paid.amount:count{by=Paid.buyer}
stats.DIFFERENT = Paid.amount:uniq{by=Paid.buyer}
stats.MEAN = Paid.amount:avg{by=Paid.buyer}
stats.LOW = Paid.amount:min{by=Paid.buyer}
stats.HIGH = Paid.amount:max{by=Paid.buyer}
dwh.USER_STATS = stats

local grand = tq.Unit:materialized_as{
    database="dwh", table="GRAND", refresh={mode="incremental"}}
grand.TOTAL = Paid.amount:sum()
grand.N = Paid:count()
dwh.GRAND = grand
"#;

fn check_stats(c: &Case) {
    c.compare(
        "USER_STATS",
        "ID,TOTAL,N,DIFFERENT,MEAN,LOW,HIGH",
        1,
        "SELECT u.ID, SUM(d.AMOUNT), NULLIF(COUNT(d.AMOUNT),0),
                NULLIF((SELECT COUNT(*) FROM (SELECT x.AMOUNT FROM live_deals x WHERE x.BUYER_ID=u.ID AND x.STATUS='paid' AND x.AMOUNT IS NOT NULL GROUP BY x.AMOUNT)),0), AVG(d.AMOUNT), MIN(d.AMOUNT), MAX(d.AMOUNT)
         FROM live_users u LEFT JOIN live_deals d ON d.BUYER_ID=u.ID AND d.STATUS='paid'
         GROUP BY u.ID",
    );
}

#[test]
fn eager_image_slow_user_measures_and_empty_unit() {
    let c = Case::new(&(example::model() + MEASURES));
    c.users(7..=13); // 13 has no observations throughout.
    for (i, batch) in history(&c).into_iter().enumerate() {
        let id = i as u64 + 1;
        if id == 7 {
            for key in 1..=101 {
                c.delete("DEALS", id, key);
            }
        }
        let deals = c.ingest(id, batch.breaking, &batch.rows);
        let totals = c.run("BUYER_TOTALS", &[]);
        c.check_totals();
        if totals.plan.action == Action::Incremental {
            super::candidates::verify(&c, &totals, None);
        }
        if id == 2 {
            assert_eq!(totals.plan.action, Action::Incremental);
            assert_eq!(totals.candidates(None), 0);
            assert_eq!(totals.candidates(Some("DEALS")), 0);
            assert_eq!(totals.candidates(Some("TOTAL")), 1);
            assert_eq!(totals.receipt.counters.updated, 1);
        }
        if id % 2 == 1 {
            let stats = c.run("USER_STATS", &[]);
            assert_eq!(stats.position("DEALS"), deals.receipt.publication.version);
            check_stats(&c);
            if id == 3 {
                assert_eq!(stats.receipt.counters.written, 0);
            }
        }
        c.run("GRAND", &[]);
        c.compare(
            "GRAND",
            "TOTAL,N",
            0,
            "SELECT SUM(AMOUNT), NULLIF(COUNT(*),0) FROM live_deals WHERE STATUS='paid'",
        );
    }
}

#[test]
fn accumulated_batches_and_lost_acknowledgement() {
    let c = Case::new(&example::model());
    c.users(7..=13);
    for (i, batch) in history(&c).into_iter().enumerate() {
        let id = i as u64 + 1;
        if id == 7 {
            for key in 1..=101 {
                c.delete("DEALS", id, key);
            }
        }
        c.stage(id, &batch.rows);
        c.publish("DEALS", id, batch.breaking);
        if !matches!(id, 1 | 6 | 7) {
            continue;
        }
        if id == 6 {
            let recovered = super::recovery::after_commit(&c, "DEALS", &[]);
            assert_eq!(recovered.position("DEALS_HISTORY"), id);
            c.check_deals();
        }
        let source = c.run("DEALS", &[]);
        assert_eq!(source.position("DEALS_HISTORY"), id);
        c.check_deals();
        let totals = c.run("BUYER_TOTALS", &[]);
        assert_eq!(totals.position("DEALS"), source.receipt.publication.version);
        c.check_totals();
        if totals.plan.action == Action::Incremental {
            super::candidates::verify(&c, &totals, None);
        }
        let applied = rows(
            &c.dwh,
            "SELECT * FROM DEALS_CHANGES ORDER BY version,new_ID,old_ID",
        );
        c.run("DEALS", &[]);
        assert_eq!(
            rows(
                &c.dwh,
                "SELECT * FROM DEALS_CHANGES ORDER BY version,new_ID,old_ID"
            ),
            applied
        );
    }
}

const TRACKED: &str = r#"
local Paid=Deal:filter(Deal.status:eq("paid"))
local tracked = Paid | Deal:filter(Deal.amount:gt(90))
local lines = tracked:materialized_as{
    database="dwh", table="LINES", refresh={mode="incremental"}}
lines.ID = tracked.id.key[1]
lines.COUNTRY = tracked.buyer.country
lines.PREVIOUS_AMOUNT = tracked.amount:lag{partition_by=tracked.buyer.id.key[1], order_by=tracked.id.key[1]}
dwh.LINES = lines

local pair = tq.tuple{buyer=Paid.buyer.id.key[1], area=Paid.buyer.country}
local keys = pair:image()
keys.n = Paid:count{by=pair}
shop.BuyerAreas = keys
local areas = shop.BuyerAreas:materialized_as{
    database="dwh", table="AREAS", refresh={mode="incremental"}}
areas.BUYER = shop.BuyerAreas.buyer
areas.AREA = shop.BuyerAreas.area
areas.N = shop.BuyerAreas.n
dwh.AREAS = areas
"#;

fn check_tracked(c: &Case) {
    c.run("LINES", &[]);
    c.compare(
        "LINES",
        "ID,COUNTRY,PREVIOUS_AMOUNT",
        1,
        "SELECT d.ID,u.COUNTRY,LAG(d.AMOUNT) OVER(PARTITION BY d.BUYER_ID ORDER BY d.ID)
         FROM live_deals d JOIN live_users u ON u.ID=d.BUYER_ID
         WHERE d.STATUS='paid' OR d.AMOUNT>90",
    );
    c.run("AREAS", &[]);
    c.compare(
        "AREAS",
        "BUYER,AREA,N",
        2,
        "SELECT d.BUYER_ID,u.COUNTRY,COUNT(*) FROM live_deals d
         JOIN live_users u ON u.ID=d.BUYER_ID WHERE d.STATUS='paid'
         GROUP BY d.BUYER_ID,u.COUNTRY",
    );
}

#[test]
fn reference_changes_and_union_preserve_complete_window_partitions() {
    let model = example::model()
        .replace(
            "history.User =",
            "UserV1:declare('country',tq.String | nil)\nhistory.User =",
        )
        .replace(
            "dwh.USERS_HISTORY =",
            "users.COUNTRY = U.country\ndwh.USERS_HISTORY =",
        )
        .replace("dwh.USERS =", "users.COUNTRY = User.country\ndwh.USERS =")
        .replace(
            "V:declare(\"buyer\", shop.User)",
            "V:declare(\"buyer_id\", tq.Integer)",
        )
        .replace(
            "states.BUYER_ID = H.buyer.id.key[1]",
            "states.BUYER_ID = H.buyer_id",
        )
        .replace(
            "current.BUYER_ID = Deal.buyer.id.key[1]",
            "current.BUYER_ID = Deal.buyer_id\nDeal.buyer=User.id.key[1]:inverse(Deal.buyer_id)",
        )
        + TRACKED;
    let c = Case::new(&model);
    c.raw
        .execute("ALTER TABLE USERS ADD COLUMN COUNTRY TEXT", [])
        .unwrap();
    c.users(7..=13);
    for (i, batch) in history(&c).into_iter().enumerate() {
        let id = i as u64 + 1;
        if id == 7 {
            for key in 1..=101 {
                c.delete("DEALS", id, key);
            }
        }
        if id == 5 {
            // Move a reference and update its new target on the same interval.
            c.raw
                .execute(
                    "INSERT INTO USERS(_batch_id,ID,COUNTRY)
                            VALUES(3,8,'')",
                    [],
                )
                .unwrap();
            c.publish("USERS", 3, false);
            c.run("USERS", &[]);
        }
        c.ingest(id, batch.breaking, &batch.rows);
        check_tracked(&c);
        if id == 1 {
            // No deal event, yet all referring facts need the new country.
            c.raw
                .execute(
                    "INSERT INTO USERS(_batch_id,ID,COUNTRY)
                            VALUES(2,7,'all')",
                    [],
                )
                .unwrap();
            c.publish("USERS", 2, false);
            c.run("USERS", &[]);
            check_tracked(&c);
        }
    }
}

#[test]
fn refresh_requires_a_proven_order_even_when_recomputing_whole_partitions() {
    let source = example::model();
    let c = Case::new(&source);
    c.users(7..=7);
    c.ingest(
        1,
        false,
        &[Deal(2, 7, Some(40), "paid"), Deal(1, 7, Some(10), "paid")],
    );
    let model = |expr: &str| {
        format!(
            r#"{source}
local lines = Deal:materialized_as{{
    database="dwh", table="LINES", refresh={{mode="incremental"}}}}
lines.ID = Deal.id.key[1]
lines.POSITION_IN_GROUP = {expr}
dwh.LINES = lines
"#
        )
    };
    for (name, expr) in [
        ("ROW_NUMBER", "Deal.id.key[1]:row_number{order_by=Deal.status}"),
        (
            "LAG",
            "Deal.amount:lag{partition_by=Deal.buyer.id.key[1], order_by=Deal.status}:coalesce(0)",
        ),
    ] {
        c.revise(&model(expr));
        let error = c.reject("LINES", None);
        assert!(
            error.contains(name) && error.contains("deterministic order"),
            "{error}"
        );
    }
    c.revise(&model(
        "Deal.id.key[1]:row_number{partition_by=Deal.buyer.id.key[1], order_by={Deal.status, Deal.id.key[1]}}",
    ));
    c.run("LINES", &[]);
    c.compare(
        "LINES",
        "ID,POSITION_IN_GROUP",
        1,
        "SELECT ID, ROW_NUMBER() OVER(PARTITION BY BUYER_ID ORDER BY STATUS, ID) FROM live_deals",
    );
}
