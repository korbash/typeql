//! Reuse one named metric through two roles. The independent oracle reads
//! only published raw rows, including when a consumer skips publications.
use super::fixture::Case;
use rusqlite::params;

const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("version", tq.Integer)
User:declare("ingested_at", tq.Time)
User:declare("mentor", User)
User:declare("sponsor", User)
User:declare("score", tq.Integer | nil)

local users = User:materialized_as {
    database = "dwh", table = "USERS",
    changes = {
        input = {database = "raw", table = "USERS"},
        mutable = {MENTOR_ID = true, SPONSOR_ID = true, SCORE = true},
    },
}
users.ID = User.id
users.VERSION = User.version
users.INGESTED_AT = User.ingested_at
users.MENTOR_ID = User.mentor.id
users.SPONSOR_ID = User.sponsor.id
users.SCORE = User.score
dwh.USERS = users

User.mentor_score = User.mentor.score
User.choice = User.mentor.mentor_score:coalesce(User.sponsor.mentor_score)
local scores = User:materialized_as {
    database = "dwh", table = "SCORES", refresh = {mode = "incremental"},
}
scores.ID = User.id
scores.MENTOR_SCORE = User.mentor_score
scores.CHOICE = User.choice
scores.SPONSOR_CHOICE = User.sponsor.choice
dwh.SCORES = scores
"#;

const ORACLE: &str = "
    WITH choices AS (
        SELECT u.ID, u.SPONSOR_ID, m.SCORE, COALESCE(mm.SCORE, sm.SCORE) AS choice
        FROM live_users u
        JOIN live_users m ON m.ID = u.MENTOR_ID
        JOIN live_users s ON s.ID = u.SPONSOR_ID
        JOIN live_users mm ON mm.ID = m.MENTOR_ID
        JOIN live_users sm ON sm.ID = s.MENTOR_ID
    )
    SELECT u.ID, u.SCORE, u.choice, s.choice
    FROM choices u JOIN choices s ON s.ID = u.SPONSOR_ID";

fn replay(seed: u64, delayed: bool) {
    const USERS: u64 = 20;
    let c = Case::new(MODEL);
    c.raw
        .execute_batch(
            "ALTER TABLE USERS ADD COLUMN MENTOR_ID INTEGER;
             ALTER TABLE USERS ADD COLUMN SPONSOR_ID INTEGER;
             ALTER TABLE USERS ADD COLUMN SCORE INTEGER;",
        )
        .unwrap();
    let mut state = seed;
    let mut draw = |limit: u64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (state >> 32) % limit
    };
    for step in 1..=6 {
        let context = format!("seed={seed} step={step} delayed={delayed}");
        c.trace(&context);
        eprintln!("{context}");
        let snapshot = matches!(step, 1 | 4);
        let tx = c.raw.unchecked_transaction().unwrap();
        let mut seq = 0;
        for id in 1..=USERS {
            if !snapshot && draw(5) != 0 {
                continue;
            }
            seq += 1;
            let mentor = 1 + draw(USERS);
            let sponsor = 1 + draw(USERS);
            let score = [None, Some(-2), Some(0), Some(3)][draw(4) as usize];
            tx.execute(
                "INSERT INTO USERS(_batch_id,_seq,_op,ID,MENTOR_ID,SPONSOR_ID,SCORE)
                 VALUES(?,?,'update',?,?,?,?)",
                params![step, seq, id, mentor, sponsor, score],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        c.publish(
            "USERS",
            step,
            if snapshot { "snapshot" } else { "delta" },
            false,
        );
        c.run("USERS", &[]);
        c.compare(
            "USERS",
            "ID,MENTOR_ID,SPONSOR_ID,SCORE",
            1,
            "SELECT ID,MENTOR_ID,SPONSOR_ID,SCORE FROM live_users",
        );
        if !delayed || matches!(step, 1 | 3 | 6) {
            c.run("SCORES", &[]);
            c.compare("SCORES", "ID,MENTOR_SCORE,CHOICE,SPONSOR_CHOICE", 1, ORACLE);
        }
    }
}

#[test]
fn shared_metric_through_multiple_roles_matches_raw_joins_at_each_cut() {
    for seed in [17, 103] {
        replay(seed, false);
        replay(seed, true);
    }
}
