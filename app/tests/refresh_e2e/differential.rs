//! Reuse one named metric through two roles. The independent oracle reads
//! only published raw rows, including when a consumer skips publications.
use super::fixture::Case;
use rusqlite::params;

const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
local history=tq.namespace("history")
local State=tq.history{id=tq.Integer,revision=tq.Integer}
local V=State(1)
V:declare("mentor_id", tq.Integer)
V:declare("sponsor_id", tq.Integer)
V:declare("score", tq.Integer | nil)
history.User=tq.one_of{V, State("deleted")}
local H=history.User
local h=H:materialized_as{database="dwh",table="USERS_HISTORY",changes={input={database="raw",table="USERS"}}}
h.id=H.key.id.key[1]
h.revision=H.revision
h.VERSION=H.version
h.GENERATION=H.batch.generation
h.BATCH_ID=H.batch.batch_id
h.MENTOR_ID = H.mentor_id
h.SPONSOR_ID = H.sponsor_id
h.SCORE = H.score
dwh.USERS_HISTORY=h
shop.User=H:current()
local User=shop.User
local u = User:materialized_as{database="dwh",table="USERS",refresh={mode="incremental"}}
u.ID = User.id.key[1]
u.VERSION=User.version
u.MENTOR_ID = User.mentor_id
u.SPONSOR_ID = User.sponsor_id
u.SCORE = User.score
dwh.USERS=u
User.mentor = User.id.key[1]:inverse(User.mentor_id)
User.sponsor = User.id.key[1]:inverse(User.sponsor_id)


User.mentor_score = User.mentor.score
User.choice = User.mentor.mentor_score:coalesce(User.sponsor.mentor_score)
local scores = User:materialized_as {
    database = "dwh", table = "SCORES", refresh = {mode = "incremental"},
}
scores.ID = User.id.key[1]
scores.MENTOR_SCORE = User.mentor_score
scores.CHOICE = User.choice
scores.SPONSOR_CHOICE = User.sponsor.choice
dwh.SCORES = scores
"#;

const ORACLE: &str = "
    WITH current AS MATERIALIZED (SELECT * FROM live_users), choices AS MATERIALIZED (
        SELECT u.ID, u.SPONSOR_ID, m.SCORE, COALESCE(mm.SCORE, sm.SCORE) AS choice
        FROM current u
        JOIN current m ON m.ID = u.MENTOR_ID
        JOIN current s ON s.ID = u.SPONSOR_ID
        JOIN current mm ON mm.ID = m.MENTOR_ID
        JOIN current sm ON sm.ID = s.MENTOR_ID
    )
    SELECT u.ID, u.SCORE, u.choice, s.choice
    FROM choices u JOIN choices s ON s.ID = u.SPONSOR_ID";

fn replay(seed: u64, delayed: bool) {
    const USERS: u64 = 20;
    let c = Case::new(MODEL);
    c.raw
        .execute_batch(
            "ALTER TABLE USERS ADD COLUMN MENTOR_ID INTEGER NOT NULL;
             ALTER TABLE USERS ADD COLUMN SPONSOR_ID INTEGER NOT NULL;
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
        let all_users = matches!(step, 1 | 4);
        // Each live row gets the next revision of this ID in the fixture.
        let tx = c.raw.unchecked_transaction().unwrap();
        for id in 1..=USERS {
            if !all_users && draw(5) != 0 {
                continue;
            }

            let mentor = 1 + draw(USERS);
            let sponsor = 1 + draw(USERS);
            let score = [None, Some(-2), Some(0), Some(3)][draw(4) as usize];
            tx.execute(
                "INSERT INTO USERS(_batch_id,ID,MENTOR_ID,SPONSOR_ID,SCORE)
                 VALUES(?,?,?,?,?)",
                params![step, id, mentor, sponsor, score],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        c.publish("USERS", step, false);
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
