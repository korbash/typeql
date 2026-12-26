use super::super::tests::{column, contract};
use super::*;
use crate::{
    datum::Datum,
    history::FieldSource,
    semantic_plan::{identity::BuiltinKind, Type},
    storage::bindings::history::{InputField, Wire},
};
use rusqlite::Connection;

#[test]
fn family_decode_and_view_agree_on_priority_sources_and_absence() -> Result<()> {
    let rules = contract();
    let columns = [
        column("id", P::Text, false),
        column("revision", P::Int, false),
        column("V", P::Int, false),
        column("X", P::Text, true),
        column("K", P::Text, true),
    ];
    let key = ["id".to_owned(), "revision".into()];
    let schema = Schema::new(&rules, &columns, &key, "sqlite")?;
    let layout = HistoryContract {
        family: true,
        targets: vec![],
        identity: "example".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "V".into(),
        batch_id: "B".into(),
        generation: "G".into(),
        branches: Default::default(),
        branch_formulas: Default::default(),
        decoding: "formats".into(),
    };
    let field = |name: &str, source: FieldSource, ty| InputField {
        name: name.into(),
        source,
        wire: Wire::Value(ty),
        optional: false,
    };
    let text = Type::builtin(BuiltinKind::String);
    let marker = Type::builtin(BuiltinKind::Bool).literal(&Datum::Boolean(true))?;
    let name = field("name", FieldSource::Json("version".into()), text.clone());
    let owner = field("owner", FieldSource::Key(vec![]), text);
    let mut decoder = Decoder {
        schema: &schema,
        layout: &layout,
        input: "events".into(),
        keys: None,
        params: DocumentStorage::Text,
        branches: vec![
            InputBranch {
                label: -1,
                fields: vec![field("removed", FieldSource::Json("gone".into()), marker)],
            },
            InputBranch {
                label: 7,
                fields: vec![name, owner],
            },
            InputBranch {
                label: -8,
                fields: vec![],
            },
        ],
        paths: [
            ("id", "id"),
            ("revision", "revision"),
            ("V", "version"),
            ("X", "name"),
            ("K", "owner"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), vec![v.into()]))
        .collect(),
    };
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        r#"CREATE TABLE events(_batch_id,id,revision,params);
        INSERT INTO events VALUES(1,'a',1,'{"gone":true,"version":"x"}'),
        (1,'a',2,'{"gone":false,"version":"","owner":"not a"}'),
        (1,'a',3,'{"version":42}'),(1,'a',4,'[]'),(1,'a',5,'{');"#,
    )
    .unwrap();
    let run = |decoder: &Decoder<'_, '_>, rows| -> Result<_> {
        relation::with_interning(|| {
            let mut ctes = Vec::new();
            let query = decoder.rows(&mut ctes, "", rows, "generation")?;
            relation::print_for(&ctes, &query, Dialect::Snowflake)?;
            let sql = relation::print_for(&ctes, &query, Dialect::Sqlite)?;
            let mut stmt = db
                .prepare(&format!("SELECT V,X,K FROM ({sql}) ORDER BY revision"))
                .unwrap_or_else(|e| panic!("{e}\n{sql}"));
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, Option<i64>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            Ok(rows)
        })
    };
    for mode in [Rows::Batch(1), Rows::Prefix(1), Rows::Accepted] {
        assert_eq!(
            run(&decoder, mode)?,
            [
                (Some(-1), None, None),
                (Some(7), Some("".into()), Some("a".into())),
                (Some(-8), None, None),
                (None, None, None),
                (None, None, None),
            ]
        );
    }
    decoder.branches.pop();
    assert_eq!(run(&decoder, Rows::Batch(1))?[2].0, None);
    Ok(())
}
