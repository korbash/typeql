//! Adapter-owned relations for the planner's read-only jobs. Only their DDL
//! is allowed before the publication transaction.
use super::*;
use std::collections::BTreeMap;

type Layout = BTreeMap<String, InputColumn>;

fn column(ty: &str, nullable: bool) -> InputColumn {
    InputColumn {
        ty: ty.into(),
        nullable,
    }
}

pub(super) fn layout(d: &Definition) -> Result<Layout> {
    let mut fields = Layout::from([("UPDATED_AT".into(), column("TIMESTAMP_TZ", false))]);
    for s in &d.slots {
        let nullable = s.nullable && !(d.is_scalar_key() && d.key.contains(&s.name));
        if fields
            .insert(s.name.clone(), column(ty(s)?, nullable))
            .is_some()
        {
            return Err("duplicate or reserved Snowflake refresh column".into());
        }
    }
    if d.view && d.history.is_none() {
        fields.remove("UPDATED_AT");
    }
    Ok(fields)
}

pub(super) fn journal_layout(d: &Definition) -> Result<Layout> {
    let mut fields = Layout::from([
        ("GENERATION".into(), column("VARCHAR", false)),
        ("VERSION".into(), column("NUMBER(38,0)", false)),
        ("WAS_PRESENT".into(), column("BOOLEAN", false)),
        ("IS_PRESENT".into(), column("BOOLEAN", false)),
    ]);
    // Fields introduced by a migration are absent from earlier versions.
    for s in &d.slots {
        let name = &s.name;
        if d.key.contains(name) {
            fields.insert(format!("key_{name}"), column(ty(s)?, true));
        }
        for prefix in ["old", "new"] {
            fields.insert(format!("{prefix}_{name}"), column(ty(s)?, true));
        }
        fields.insert(format!("changed_{name}"), column("BOOLEAN", true));
    }
    Ok(fields)
}

fn key(k: &str) -> String {
    quote(&format!("key_{k}"))
}

fn names(s: &str) -> [String; 4] {
    ["old", "new", "changed", "write"].map(|prefix| quote(&format!("{prefix}_{s}")))
}

fn stage(stage: Stage<'_>) -> String {
    quote(&stage.name())
}

fn list<T>(items: &[T], f: impl Fn(&T) -> String) -> String {
    items.iter().map(f).collect::<Vec<_>>().join(", ")
}

pub(super) fn column_list(layout: &Layout) -> String {
    layout
        .iter()
        .map(|(name, c)| {
            format!(
                "{} {}{}",
                quote(name),
                c.ty,
                if c.nullable { "" } else { " NOT NULL" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn temporary(p: &mut Program, name: &str, layout: &Layout) {
    let columns = column_list(layout);
    p.ddl(format!("CREATE TEMPORARY TABLE {name} ({columns})"));
}

// In both joins the left relation is a physical table and the right is a
// journal or patch. A tuple may have NULL in every role. Unit has no roles.
fn key_match(d: &Definition) -> String {
    if d.key.is_empty() {
        return "TRUE".into();
    }
    d.key
        .iter()
        .map(|k| format!("t.{} IS NOT DISTINCT FROM p.{}", quote(k), key(k)))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn unique(relation: &str, keys: &str) -> String {
    let group = if keys.is_empty() {
        String::new()
    } else {
        format!(" GROUP BY {keys}")
    };
    format!("NOT EXISTS (SELECT COUNT(*) FROM {relation}{group} HAVING COUNT(*) > 1)")
}

/// Resolve columns against the layout actually available at the lower cut.
/// An added copy can use a retained equation. An unrelated addition cannot
/// masquerade as an observation of NULL at that cut.
fn before_fields(d: &Definition, old: &Definition) -> Result<Vec<(String, String)>> {
    if old.target != d.target
        || !old.same_row_key(d)
        || old
            .slots
            .iter()
            .any(|s| !d.slots.iter().any(|n| n.name == s.name && n.ty == s.ty))
    {
        return Err("unavailable prior Snowflake key or layout".into());
    }
    let mut fields = old
        .slots
        .iter()
        .map(|s| (s.name.clone(), s.name.clone()))
        .collect::<Vec<_>>();
    for added in d
        .slots
        .iter()
        .filter(|s| !old.slots.iter().any(|o| s.name == o.name))
    {
        let source = if d.history.is_some() {
            d.history_copy_source(old, added).ok().flatten()
        } else {
            old.slots.iter().find(|o| o.formula == added.formula)
        };
        if let Some(source) = source {
            fields.push((added.name.clone(), source.name.clone()));
        }
    }
    Ok(fields)
}

fn earliest(d: &Definition, from: &Position, to: &Position, columns: &str) -> String {
    let partition = if d.key.is_empty() {
        String::new()
    } else {
        format!("PARTITION BY {}", list(&d.key, |k| key(k)))
    };
    format!(
        "WITH versions AS (
        SELECT j.*, MIN(VERSION) OVER ({partition}) AS _tq_first_version
        FROM {} j WHERE GENERATION = {} AND VERSION > {} AND VERSION <= {}
    ) SELECT {columns} FROM versions WHERE VERSION = _tq_first_version",
        journal(d),
        lit(&to.generation),
        from.version,
        to.version
    )
}

fn history_cut(d: &Definition, ancestors: &[Position]) -> Result<String> {
    let h = d.history.as_ref().ok_or("missing history contract")?;
    let input = d.input.as_ref().ok_or("missing history source")?;
    let pin = ancestors
        .iter()
        .find(|p| &p.address == input)
        .ok_or("missing accepted history position")?;
    // Rows carried over from prior generations keep their original witnesses.
    // The batch is exclusively a visibility bound. Current uses max(revision).
    Ok(format!(
        "SELECT * FROM {} WHERE {} <> {} OR {} <= {}",
        table(&d.address),
        quote(&h.generation),
        lit(&pin.generation),
        quote(&h.batch_id),
        pin.version
    ))
}

fn prior_queries(
    d: &Definition,
    old: &Definition,
    first: &str,
    table: &str,
) -> Result<(String, String)> {
    let fields = before_fields(d, old)?;
    let join = key_match(d);
    let current = list(&fields, |(alias, s)| {
        format!("t.{} AS {}", quote(s), quote(alias))
    });
    let before = list(&fields, |(alias, s)| {
        format!("p.{} AS {}", names(s)[0], quote(alias))
    });
    let baseline = format!(
        "SELECT {current} FROM {table} t LEFT JOIN {first} p ON {join} WHERE p.VERSION IS NULL
         UNION ALL SELECT {before} FROM {first} p WHERE p.WAS_PRESENT"
    );
    let keys = if d.key.is_empty() {
        "1 AS _tq_unit".into()
    } else {
        list(&d.key, |k| format!("p.{} AS {}", key(k), quote(k)))
    };
    let mut differs = vec!["p.WAS_PRESENT <> (t.UPDATED_AT IS NOT NULL)".to_owned()];
    differs.extend(old.slots.iter().map(|s| {
        format!(
            "t.{} IS DISTINCT FROM p.{}",
            quote(&s.name),
            names(&s.name)[0]
        )
    }));
    // Compare the endpoints. A -> B -> A and absent -> inserted -> deleted
    // must not generate work for a lagging consumer.
    let changed = format!(
        "SELECT {keys} FROM {first} p LEFT JOIN {table} t ON {join} WHERE {}",
        differs.join(" OR ")
    );
    Ok((baseline, changed))
}

fn prior_input(db: &Db, p: &mut Program, i: &Interval) -> Result<()> {
    let Some(d) = i.definition.as_ref().filter(|_| i.history) else {
        return Ok(());
    };
    let Some(from) = &i.from else { return Ok(()) };
    if from.generation != i.to.generation || from.version > i.to.version {
        return Err("invalid Snowflake journal interval".into());
    }
    if d.view {
        let h = d
            .history
            .as_ref()
            .ok_or("formula views have no delta journal")?;
        let through = inputs::history_bound(db, from, d)?;
        let prior = stage(Stage::Before(&d.address));
        let changed = stage(Stage::Changed(&d.address));
        let upper = stage(Stage::At(&d.address));
        let keys = list(&d.key, |k| quote(k));
        let batch = quote(&h.batch_id);
        p.ddl(format!(
            "CREATE TEMPORARY VIEW {prior} AS SELECT * FROM {upper} WHERE {batch}<={through}"
        ));
        p.ddl(format!(
            "CREATE TEMPORARY VIEW {changed} AS SELECT {keys} FROM {upper} WHERE {batch}>{through}"
        ));
        return Ok(());
    }
    let old = inputs::prior_input(db, from)?;
    let address = &i.to.address;
    let first = quote(&format!("_tq_first_{}", address.stage_suffix()));
    let upper = if d.history.is_some() {
        stage(Stage::At(address))
    } else {
        table(address)
    };
    let (baseline, changed) = prior_queries(d, &old, &first, &upper)?;
    let before = stage(Stage::Before(address));
    let keys = stage(Stage::Changed(address));
    let log = journal_layout(d)?;
    let fields = log
        .keys()
        .map(|name| quote(name))
        .collect::<Vec<_>>()
        .join(", ");
    temporary(p, &first, &log);
    p.dml(format!(
        "INSERT INTO {first} {}",
        earliest(d, from, &i.to, &fields)
    ));
    p.contract(unique(&first, &list(&d.key, |k| key(k))));
    // Infer only the projected column types before the transaction.
    for (name, query) in [(before, baseline), (keys, changed)] {
        p.ddl(format!(
            "CREATE TEMPORARY TABLE {name} AS SELECT * FROM ({query}) WHERE FALSE"
        ));
        p.dml(format!("INSERT INTO {name} {query}"));
    }
    Ok(())
}

// A history addition and a derived patch share one physical journal layout.
// Always address columns by name, also after a compatible ALTER TABLE.
pub(super) fn insert_log(d: &Definition, publication: &Position, source: &str) -> String {
    log_sql(d, publication, source, None)
}

fn log_sql(d: &Definition, publication: &Position, source: &str, changes: Option<&str>) -> String {
    let mut fields = vec!["GENERATION, VERSION, WAS_PRESENT, IS_PRESENT".to_owned()];
    let mut values = vec![
        lit(&publication.generation),
        publication.version.to_string(),
    ];
    values.push(
        if changes.is_some() {
            "p.WAS_PRESENT, p.IS_PRESENT"
        } else {
            "FALSE, TRUE"
        }
        .into(),
    );
    for slot in &d.slots {
        let name = &slot.name;
        let [old, new, changed, _] = names(name);
        let physical = quote(name);
        if d.key.contains(name) {
            fields.push(key(name));
            values.push(format!(
                "p.{}",
                if changes.is_some() {
                    key(name)
                } else {
                    physical.clone()
                }
            ));
        }
        fields.push(format!("{old}, {new}, {changed}"));
        values.push(if changes.is_some() {
            format!("p.{old}, p.{new}, p.{changed}")
        } else {
            format!("NULL, p.{physical}, TRUE")
        });
    }
    let filter = changes.map_or_else(String::new, |c| format!(" WHERE {c}"));
    format!(
        "INSERT INTO {} ({}) SELECT {} FROM {source} p{filter}",
        journal(d),
        fields.join(", "),
        values.join(", ")
    )
}

const PATCH: &str = "\"_tq_patch\"";

fn prepare_patch(p: &mut Program, d: &Definition, sql: &str) -> Result<()> {
    let mut fields = journal_layout(d)?;
    fields.remove("GENERATION");
    fields.remove("VERSION");
    let mut projection = vec![
        r#"s."was_present" AS WAS_PRESENT"#.to_owned(),
        r#"s."is_present" AS IS_PRESENT"#.to_owned(),
    ];
    for slot in &d.slots {
        let name = &slot.name;
        fields.insert(format!("write_{name}"), column("BOOLEAN", false));
        let [old, new, changed, write] = names(name);
        projection.push(format!("s.{old}, s.{new}, s.{changed}, s.{write}"));
        if d.key.contains(name) {
            projection.push(format!(
                r#"CASE WHEN s."was_present" THEN s.{old} ELSE s.{new} END AS {}"#,
                key(name)
            ));
        }
    }
    temporary(p, PATCH, &fields);
    let columns = fields
        .keys()
        .map(|k| quote(k))
        .collect::<Vec<_>>()
        .join(", ");
    p.dml(format!(
        "INSERT INTO {PATCH} SELECT {columns} FROM (SELECT {} FROM ({sql}) s) staged",
        projection.join(", ")
    ));
    p.job("SQLROWCOUNT");
    Ok(())
}

fn invalid_patch(d: &Definition, old: &Definition, full: bool) -> String {
    let mut invalid = vec![
        "p.WAS_PRESENT <> (t.UPDATED_AT IS NOT NULL)".to_owned(),
        "(NOT p.WAS_PRESENT AND NOT p.IS_PRESENT)".to_owned(),
    ];
    let mut writes = Vec::new();
    for slot in &d.slots {
        let name = &slot.name;
        let [before, after, changed, write] = names(name);
        let introduced = !old.slots.iter().any(|o| &o.name == name);
        let difference = if introduced {
            invalid.push(format!("p.{before} IS NOT NULL"));
            "p.WAS_PRESENT <> p.IS_PRESENT".to_owned()
        } else {
            invalid.push(format!("p.{before} IS DISTINCT FROM t.{}", quote(name)));
            format!("p.WAS_PRESENT <> p.IS_PRESENT OR p.{before} IS DISTINCT FROM p.{after}")
        };
        invalid.push(format!("p.{changed} IS DISTINCT FROM ({difference})"));
        let should_write = if full || introduced {
            "p.IS_PRESENT".to_owned()
        } else {
            format!("p.IS_PRESENT AND p.{changed}")
        };
        invalid.push(format!("p.{write} IS DISTINCT FROM ({should_write})"));
        invalid.push(format!("(NOT p.IS_PRESENT AND p.{after} IS NOT NULL)"));
        if !slot.nullable || (d.is_scalar_key() && d.key.contains(name)) {
            invalid.push(format!("(p.IS_PRESENT AND p.{after} IS NULL)"));
        }
        if d.key.contains(name) {
            invalid.push(format!(
                "(p.WAS_PRESENT AND p.IS_PRESENT AND p.{before} IS DISTINCT FROM p.{after})"
            ));
        }
        writes.push(format!("p.{write}"));
    }
    invalid.push(format!("(p.IS_PRESENT AND NOT ({}))", writes.join(" OR ")));
    format!(
        "SELECT 1 FROM {PATCH} p LEFT JOIN {} t ON {} WHERE {}",
        stage(Stage::Old),
        key_match(d),
        invalid.join(" OR ")
    )
}

fn merge_sql(d: &Definition) -> String {
    let fields = list(&d.slots, |s| quote(&s.name));
    let after = list(&d.slots, |s| format!("p.{}", names(&s.name)[1]));
    // NULL is a computed result. Only the explicit write bit can preserve
    // the old slot, and only rows in the physical patch get a timestamp.
    let assignments = list(&d.slots, |s| {
        let col = quote(&s.name);
        let [_, new, _, write] = names(&s.name);
        format!("{col} = CASE WHEN p.{write} THEN p.{new} ELSE t.{col} END")
    });
    format!(
        "MERGE INTO {} t USING {PATCH} p ON {}
        WHEN MATCHED AND NOT p.IS_PRESENT THEN DELETE
        WHEN MATCHED THEN UPDATE SET {assignments}, UPDATED_AT = CURRENT_TIMESTAMP()
        WHEN NOT MATCHED AND p.IS_PRESENT THEN INSERT ({fields}, UPDATED_AT)
            VALUES ({after}, CURRENT_TIMESTAMP())",
        table(&d.address),
        key_match(d)
    )
}

fn publish(
    p: &mut Program,
    d: &Definition,
    old: &Definition,
    publication: &Position,
    full: bool,
    before: u64,
) {
    p.contract(unique(PATCH, &list(&d.key, |k| key(k))));
    p.contract(format!("NOT EXISTS ({})", invalid_patch(d, old, full)));
    let changed = d
        .slots
        .iter()
        .map(|s| format!("p.{}", names(&s.name)[2]))
        .collect::<Vec<_>>()
        .join(" OR ");
    p.require(format!(
        "NOT EXISTS (SELECT 1 FROM {} WHERE GENERATION = {} AND VERSION = {})",
        journal(d),
        lit(&publication.generation),
        publication.version
    ));
    p.dml(log_sql(d, publication, PATCH, Some(&changed)));
    p.dml(merge_sql(d));
    p.patch_counts(PATCH, &changed, before);
}

pub(super) fn build(
    db: &Db,
    p: &mut Program,
    plan: &RefreshPlan,
    publication: &Position,
) -> Result<()> {
    let d = &plan.definition;
    let bound = plan
        .request
        .discovery
        .as_ref()
        .ok_or("missing bound Snowflake discovery")?;
    let current = table(&d.address);
    if d.view {
        if let Some(cardinality) = d.single_row {
            let comparison = if cardinality == SingleRow::Required {
                "=1"
            } else {
                "<=1"
            };
            p.contract(format!("SELECT COUNT(*){comparison} FROM {current}"));
        }
        for job in &plan.jobs {
            if job.role != JobRole::Check {
                return Err("unexpected formula view write".into());
            }
            p.check(&d.target, &job.id, job.sql.trim().trim_end_matches(';'));
        }
        p.unchanged(0);
        return Ok(());
    }
    let baseline = stage(Stage::Old);
    let old = bound
        .previous
        .as_ref()
        .filter(|_| plan.action != Action::Reset)
        .map_or(d, |r| &r.definition);
    let fields = list(&old.slots, |s| quote(&s.name));
    let before = bound
        .previous
        .as_ref()
        .filter(|_| plan.action != Action::Reset)
        .map_or(0, |r| r.counters.rows_after);
    if plan.action == Action::Reset {
        p.dml(format!("DELETE FROM {current}"));
    }
    p.ddl(format!(
        "CREATE TEMPORARY VIEW {baseline} AS SELECT {fields},UPDATED_AT FROM {current}"
    ));
    for interval in &bound.intervals {
        if let Some(history) = interval.definition.as_ref().filter(|d| d.history.is_some()) {
            let name = stage(Stage::At(&interval.to.address));
            let select = history_cut(history, &interval.ancestors)?;
            p.ddl(format!("CREATE TEMPORARY VIEW {name} AS {select}"));
        }
        if plan.action == Action::Incremental {
            prior_input(db, p, interval)?;
        }
    }
    let mut prepared = false;
    for job in &plan.jobs {
        let sql = job.sql.trim().trim_end_matches(';');
        match &job.role {
            JobRole::Check => {
                if prepared {
                    // The compiler checks the complete after-images of
                    // surviving rows, including unchanged slots.
                    let projection = list(&d.slots, |s| {
                        format!("{} AS {}", names(&s.name)[1], quote(&s.name))
                    });
                    p.ddl(format!("CREATE TEMPORARY VIEW {} AS SELECT {projection} FROM {PATCH} WHERE IS_PRESENT", stage(Stage::Changed(&d.address))));
                }
                p.check(&d.target, &job.id, sql)
            }
            JobRole::Candidates { slot } if !d.key.is_empty() => {
                let name = stage(Stage::Candidates(slot.as_deref()));
                let keys = list(&d.key, |k| quote(k));
                let mut fields = layout(d)?;
                fields.retain(|name, _| d.key.contains(name));
                temporary(p, &name, &fields);
                p.dml(format!("INSERT INTO {name} ({keys}) {sql}"));
                p.job("SQLROWCOUNT");
                p.contract(unique(&name, &keys));
            }
            JobRole::Patch { batch: None } if !prepared && plan.action != Action::Verify => {
                prepare_patch(p, d, sql)?;
                prepared = true;
            }
            _ => return Err("invalid Snowflake derived job".into()),
        }
    }
    if prepared {
        publish(
            p,
            d,
            old,
            publication,
            matches!(plan.action, Action::Full | Action::Initial | Action::Reset),
            before,
        );
    } else if plan.action == Action::Verify {
        p.unchanged(before);
    } else {
        return Err("missing Snowflake derived patch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use sqlparser::{dialect::SnowflakeDialect, parser::Parser};

    fn definition() -> Definition {
        serde_json::from_value(serde_json::json!({
            "target":"dwh.T", "address":{"database":"main","table":"T"},
            "domain":"D", "key":["A","b"], "contract":"C", "mode":"incremental",
            "slots":[
                {"name":"A","ty":"int","nullable":true,"formula":"a"},
                {"name":"b","ty":"int","nullable":true,"formula":"b"},
                {"name":"V","ty":"decimal","nullable":true,"formula":"v"}
            ]
        }))
        .unwrap()
    }

    fn pos(d: &Definition, version: u64) -> Position {
        Position {
            address: d.address.clone(),
            generation: "g".into(),
            version,
        }
    }

    fn scalar(db: &Connection, sql: &str) -> i64 {
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn refresh_sees_the_pinned_cut_even_if_a_batch_commits_between_reads() -> Result<()> {
        let db = Connection::open_in_memory()?;
        let mut d = definition();
        let mut pin = pos(&d, 1);
        pin.address.database = "raw".into();
        d.input = Some(pin.address.clone());
        d.history = Some(HistoryContract {
            family: false,
            targets: Vec::new(),
            identity: "item".into(),
            key: vec!["id".into()],
            revision: "revision".into(),
            generation: "gen".into(),
            batch_id: "delivery".into(),
            version: "branch".into(),
            branches: Default::default(),
            branch_formulas: Default::default(),
            decoding: "in declaration order".into(),
        });
        let at = |p| history_cut(&d, &[p]);
        db.execute_batch(&format!(
            "CREATE TABLE T(gen,delivery,id,revision,branch);
            INSERT INTO T VALUES('old',40,1,1,1),('g',1,1,4,0),('g',1,2,2,1);
            CREATE TEMP VIEW pinned AS {};",
            at(pin.clone())?
        ))?;
        let current = |table: &str| {
            scalar(
                &db,
                &format!(
                    "SELECT sum(id) FROM {table} h
            WHERE branch<>0 AND revision=(SELECT max(revision) FROM {table} WHERE id=h.id)"
                ),
            )
        };
        assert_eq!(current("pinned"), 2);
        db.execute_batch("INSERT INTO T VALUES('g',2,1,3,1),('g',2,2,3,0),('g',2,3,1,1)")?;
        assert_eq!(current("pinned"), 2);
        assert_eq!(scalar(&db, "SELECT count(*) FROM pinned"), 3);
        pin.version = 2;
        db.execute_batch(&format!("CREATE TEMP VIEW next_cut AS {}", at(pin)?))?;
        assert_eq!(current("next_cut"), 3);
        assert_eq!(current("next_cut"), current("T"));
        Ok(())
    }

    #[test]
    fn interval_compares_first_before_to_current_with_nullable_tuple_and_absence() -> Result<()> {
        let d = definition();
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "
            CREATE TABLE T(A,b,V,UPDATED_AT);
            INSERT INTO T VALUES (NULL,NULL,NULL,1),(2,NULL,10,1),(3,1,NULL,1),(4,1,7,1);
            CREATE TABLE T_CHANGES(GENERATION,VERSION,WAS_PRESENT,key_A,key_b,old_A,old_b,old_V);
            INSERT INTO T_CHANGES VALUES
             ('old',3,1,4,1,4,1,99), ('g',2,1,4,1,4,1,99), ('g',5,1,4,1,4,1,99),
             ('g',3,1,NULL,NULL,NULL,NULL,42),
             ('g',3,1,2,NULL,2,NULL,10), ('g',4,1,2,NULL,2,NULL,20),
             ('g',4,0,3,1,NULL,NULL,NULL),
             ('g',3,0,5,1,NULL,NULL,NULL), ('g',4,1,5,1,5,1,9),
             ('g',3,1,6,1,6,1,NULL);",
        )?;
        let first = earliest(&d, &pos(&d, 2), &pos(&d, 4), "*");
        let (before, changed) = prior_queries(&d, &d, "first_change", &table(&d.address))?;
        db.execute_batch(&format!(
            "CREATE TEMP TABLE first_change AS {first};
            CREATE TEMP TABLE baseline AS {before};
            CREATE TEMP TABLE changed AS {changed};"
        ))?;
        assert_eq!(scalar(&db, "SELECT COUNT(*) FROM baseline"), 4);
        assert_eq!(
            scalar(
                &db,
                "SELECT COUNT(*) FROM baseline WHERE
            (A IS NULL AND b IS NULL AND V=42) OR (A=2 AND V=10)
            OR (A=4 AND V=7) OR (A=6 AND V IS NULL)"
            ),
            4
        );
        assert_eq!(scalar(&db, "SELECT COUNT(*) FROM changed"), 3);
        assert_eq!(
            scalar(
                &db,
                "SELECT COUNT(*) FROM changed WHERE A IS NULL OR A IN (3,6)"
            ),
            3
        );
        Ok(())
    }

    #[test]
    fn patch_checks_separate_null_write_from_skipping_a_field_and_migration() -> Result<()> {
        let old = definition();
        let mut d = old.clone();
        d.slots.push(Slot {
            name: "copy".into(),
            ..old.slots[2].clone()
        });
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "
            CREATE TEMP TABLE _tq_old(A,b,V,UPDATED_AT);
            INSERT INTO _tq_old VALUES (NULL,NULL,42,1);
            CREATE TEMP TABLE _tq_patch(WAS_PRESENT,IS_PRESENT,key_A,key_b,
                old_A,new_A,changed_A,write_A,old_b,new_b,changed_b,write_b,
                old_V,new_V,changed_V,write_V,old_copy,new_copy,changed_copy,write_copy);
            INSERT INTO _tq_patch VALUES(1,1,NULL,NULL,
                NULL,NULL,0,0,NULL,NULL,0,0,42,NULL,1,1,NULL,NULL,0,1);",
        )?;
        let bad = format!("SELECT EXISTS ({})", invalid_patch(&d, &old, false));
        assert_eq!(scalar(&db, &bad), 0);
        db.execute_batch("UPDATE _tq_patch SET write_V=0")?;
        assert_eq!(scalar(&db, &bad), 1);
        db.execute_batch("UPDATE _tq_patch SET new_V=42, changed_V=0, new_copy=42")?;
        assert_eq!(scalar(&db, &bad), 0);
        db.execute_batch("UPDATE _tq_patch SET write_copy=0")?;
        assert_eq!(scalar(&db, &bad), 1);
        Ok(())
    }

    #[test]
    fn journal_keeps_typed_keys_and_merge_parses_in_snowflake_dialect() -> Result<()> {
        let mut d = definition();
        assert_eq!(layout(&d)?["V"].ty, "DECFLOAT");
        let log = journal_layout(&d)?;
        assert_eq!(log["key_b"].ty, "NUMBER(38,0)");
        assert_eq!(log["new_V"].ty, "DECFLOAT");
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "
            CREATE TABLE T_CHANGES(GENERATION,VERSION,WAS_PRESENT,IS_PRESENT,key_A,key_b,
                old_A,new_A,changed_A,old_b,new_b,changed_b,old_V,new_V,changed_V);
            CREATE TEMP TABLE additions(A,b,V);
            INSERT INTO additions VALUES (9007199254740992,NULL,NULL),(9007199254740993,NULL,1);",
        )?;
        db.execute_batch(&insert_log(&d, &pos(&d, 7), "additions"))?;
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM (SELECT key_A FROM T_CHANGES WHERE
            NOT WAS_PRESENT AND IS_PRESENT AND changed_V AND VERSION=7 GROUP BY key_A)"
            ),
            2
        );
        for keys in [vec!["A".into(), "b".into()], vec![]] {
            d.key = keys;
            d.slots[2].name = "quoted\"field".into();
            let sql = merge_sql(&d);
            assert_eq!(Parser::parse_sql(&SnowflakeDialect {}, &sql)?.len(), 1);
            assert!(sql.contains("CASE WHEN p.\"write_quoted\"\"field\""));
        }
        Ok(())
    }
}
