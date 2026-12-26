//! A branch of a history read from the table of the whole history.
use super::*;

/// `labelled` tells whether the table has a column for the version. `families`
/// follows the declaration of the branches.
fn model(labelled: bool, families: &str) -> String {
    let version = if labelled { "t.V=H.version\n" } else { "" };
    format!(
        r#"
local h=tq.namespace("h")
local db=tq.namespace("db")
tq.set_default_namespace(h)
tq.use(h)
local S=tq.history{{id=tq.Integer,revision=tq.Integer}}
local Live,Bad,Gone=S(1),S("error"),S("deleted")
Live:declare("name",tq.String)
Bad:declare("reason",tq.String)
{families}
h.Live=Live
h.Bad=Bad
h.Gone=Gone
local H=h.Users
h.Known=H:known()
local t=H:materialized_as{{database="fixture",table="Users"}}
t.id=H.key.id.key[1]
t.revision=H.revision
{version}t.NAME=H.name
t.REASON=H.reason
db.Users=t
"#
    )
}
const USERS: &str = "h.Users=tq.one_of{Live,Bad,Gone}";

fn display(set: &str) -> String {
    format!(
        "local h=tq.namespace('h')\nlocal S=h.{set}\nlocal out=S:with_namespace(tq.file_namespace('q'))\n\
         out.no=S:with_namespace(h).key.id.key[1]\nout.rev=S:with_namespace(h).revision\nreturn out\n"
    )
}

const LATEST: &str = "local h=tq.namespace('h')\nlocal S=h.Known\n\
    local out=S:with_namespace(tq.file_namespace('q'))\nout.no=S.id.key[1]\n\
    out.live=S:with_namespace(h).latest:is(h.Live)\nreturn out\n";

fn users() -> Value {
    let fields = [("id", "integer"), ("revision", "integer"), ("V", "integer"), ("NAME", "string"), ("REASON", "string")];
    json!([table("Users", &fields, json!([
        {"id":1,"revision":1,"V":1,"NAME":"a"},
        {"id":1,"revision":2,"V":-2,"REASON":"r"},
        {"id":2,"revision":1,"V":1,"NAME":"b"},
        {"id":3,"revision":1,"V":null}
    ]))])
}

/// A second union of some branches of the family changes no branch.
#[test]
fn branches_are_read_beside_another_union_of_the_family() {
    let small = format!("{USERS}\nh.Small=tq.one_of{{Live,Gone}}");
    for (families, sets) in [(USERS, &["Live", "Bad", "Gone"][..]), (&small, &["Live", "Bad", "Gone", "Small"])] {
        for set in sets {
            let expected = match *set {
                "Live" => json!([{"no":1,"rev":1}, {"no":2,"rev":1}]),
                "Bad" => json!([{"no":1,"rev":2}]),
                "Gone" => json!([{"no":3,"rev":1}]),
                _ => json!([{"no":1,"rev":1}, {"no":2,"rev":1}, {"no":3,"rev":1}]),
            };
            eprintln!("{families}: {set}");
            run(&sql(&model(true, families), &display(set)), &users(), expected);
        }
        run(&sql(&model(true, families), LATEST), &users(), json!([
            {"no":1,"live":false}, {"no":2,"live":true}, {"no":3,"live":false}
        ]));
    }
}

/// Without the label the rows of a branch cannot be told apart.
#[test]
fn a_branch_of_a_table_without_versions_is_refused() {
    let source = model(false, USERS);
    let queries = [display("Live"), display("Bad"), display("Gone"), LATEST.to_owned()];
    let names: Vec<_> = (0..queries.len()).map(|i| format!("query{i}.lua")).collect();
    let mut files = vec![("model.lua", source.as_str())];
    files.extend(names.iter().map(String::as_str).zip(queries.iter().map(String::as_str)));
    let model = Model::new(&files);
    assert_errors(&model.rebuild(), &[]);
    for name in &names {
        let output = model.command(&["sql", name]);
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        assert!(message.contains("no storage") && message.contains("version"), "{message}");
    }
}
