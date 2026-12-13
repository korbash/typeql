use super::*;

const DEALS: &str = r#"
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
local dwh = tq.namespace("dwh")
shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("alternate", tq.Integer, {inverse = true})
User:declare("token", tq.Integer, {inverse = true})
User:declare("country", tq.String)
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", User | nil)
local d = Deal:materialized_as{database = "dwh", table = "DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.ALT_ID = Deal.buyer.alternate
d.TOKEN = Deal.buyer.token
dwh.DEALS = d
return true
"#;

const USERS: &str = r#"
local shop = tq.use("shop")
local dwh = tq.namespace("dwh")
local User = shop.User
local u = User:materialized_as{database = "dwh", table = "USERS"}
-- keys
u.COUNTRY = User.country
dwh.USERS = u
return true
"#;

#[test]
fn buyer_lookup_tracks_changes_to_the_user_keys_alone() {
    let mut project = Project::new();
    project.write("deals.lua", Some(DEALS));
    project.write("report.lua", Some(&PAID.replace("shop.Paid", "shop.Deal")));
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.DEALS(ID INTEGER, BUYER_ID INTEGER, ALT_ID INTEGER, TOKEN INTEGER);
         INSERT INTO dwh.DEALS VALUES (1,10,20,30),(2,11,21,31),(3,NULL,NULL,NULL);
         CREATE TABLE dwh.USERS(KEY INTEGER, OTHER INTEGER, COUNTRY TEXT);
         INSERT INTO dwh.USERS VALUES (10,10,'DE'),(11,11,'FR');",
    )
    .unwrap();

    for (bindings, column, offset) in [
        ("u.KEY = User.id", "BUYER_ID", 10),
        ("u.KEY = User.alternate", "ALT_ID", 20),
        ("", "", 0),
        ("u.KEY = User.token", "TOKEN", 30),
        ("u.KEY = User.token\nu.OTHER = User.id", "TOKEN", 30),
    ] {
        let source = USERS.replace("-- keys", bindings);
        project.write(
            "users.lua",
            (!bindings.is_empty()).then_some(source.as_str()),
        );
        db.execute("UPDATE dwh.USERS SET KEY = (KEY % 10) + ?1", [offset])
            .unwrap();
        let both = bindings.contains("OTHER");
        let model = Model::new(&mut project);
        let stats = model.snapshot_for(None, |table| match table {
            "DEALS" => 3,
            "USERS" => 2,
            _ => panic!("unexpected source {table}"),
        });
        for result in [
            model.read("report.lua", None, None),
            model.compile("report.lua", &stats, None),
        ] {
            if bindings.is_empty() {
                match result {
                    Err(
                        CoreError::Invalid(message)
                        | CoreError::Read(typeql_core::ReadFailure::SqlLowering { message, .. }),
                    ) => assert!(!message.contains("search_incomplete"), "{message}"),
                    Err(error) => panic!("unexpected failure: {error:?}"),
                    Ok(_) => panic!("lookup still available after removing USERS"),
                }
                continue;
            }
            let plan = result.unwrap();
            let text = &plan.query.sql;
            if !both {
                assert!(text.contains(&format!("\"{column}\"")), "{text}");
            }
            if let Some(search) = &plan.query.search {
                let mut scans: Vec<_> = search
                    .cost
                    .operations
                    .iter()
                    .filter_map(|op| Some((op.table.as_deref()?, op.left)))
                    .collect();
                scans.sort();
                assert_eq!(scans, [("dwh.DEALS", Some(3)), ("dwh.USERS", Some(2))]);
                if both {
                    let other = search
                        .runner_up
                        .as_ref()
                        .expect("two keys on the same read");
                    assert_eq!(other.difference, Some(0), "{search:?}");
                }
            }
            let mut statement = db.prepare(&sql(&plan)).unwrap();
            let mut rows: Vec<(i64, Option<String>)> = statement
                .query_map([], |r| Ok((r.get("id")?, r.get("country")?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows.sort();
            assert_eq!(
                rows,
                [(1, Some("DE".into())), (2, Some("FR".into())), (3, None)],
                "{text}"
            );
        }
    }
}
