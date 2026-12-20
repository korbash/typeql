use super::*;

// Keep the published model as the source for the two cuts. The test adds
// a temporal revision, an optional variant field and materialized key sets.
pub(super) fn model(schema: &str) -> String {
    let contract = include_str!("../../../../docs/materialization-refresh.md");
    let mut source = contract
        .split("```lua history\n")
        .skip(1)
        .take(2)
        .map(|s| s.split_once("```").unwrap().0)
        .collect::<Vec<_>>()
        .join("\n");
    source = source
        .replace("database = \"dwh\"", &format!("database = \"{schema}\""))
        .replace(
            "database = \"raw\", table = \"",
            &format!("database = \"{schema}\", table = \"IN_"),
        )
        .replace(
            "table = \"IN_DEALS\"}},",
            "table = \"IN_DEALS\"}, on_schema_change = \"stop\"},\n    max_lag = tq.hours(24),",
        )
        .replacen("revision = tq.Integer", "revision = tq.Time", 1)
        .replace(
            "history.Deal = tq.one_of",
            "V2:declare(\"discount\", tq.Number)\nhistory.Deal = tq.one_of",
        )
        .replace(
            "states.STATUS =",
            "states.DISCOUNT = H.discount\nstates.STATUS =",
        )
        .replace(
            "current.STATUS =",
            "current.DISCOUNT = Deal.discount\ncurrent.STATUS =",
        );
    source.push_str(&format!(
        r#"
local keys = identity.Deal:materialized_as {{
    database = "{schema}", table = "DEAL_IDS", refresh = {{mode = "incremental"}},
}}
keys.ID = identity.Deal.id.key[1]
dwh.DEAL_IDS = keys
local alive = shop.User:materialized_as {{
    database = "{schema}", table = "LIVE_USERS", refresh = {{mode = "incremental"}},
}}
alive.ID = shop.User.id.key[1]
alive.NAME = shop.User.name
dwh.LIVE_USERS = alive
"#
    ));
    source
}

const INT: &str = "NUMBER(38,0)";
const TS: &str = "TIMESTAMP_TZ";

struct Format {
    table: String,
    layout: Value,
    columns: Value,
    ddl: String,
}

fn format(source: &str, version: u64, schema: u64) -> Format {
    let users = source == "IN_USERS";
    let mut slots = vec![
        ("_batch_id", INT),
        ("id", INT),
        ("revision", if users { TS } else { INT }),
    ];
    if version != 0 {
        if users {
            slots.push(("NAME", "VARCHAR"));
        } else {
            slots.extend([
                ("BUYER_ID", INT),
                ("AMOUNT", "DECFLOAT"),
                ("STATUS", "VARCHAR"),
            ]);
            if version == 2 {
                slots.push(("DISCOUNT", "DECFLOAT"));
            }
        }
    }
    let mut layout = json!({});
    let mut columns = json!({});
    let mut ddl = vec![];
    for (name, ty) in slots {
        let raw = if schema == 21 && name == "AMOUNT" {
            "PRICE"
        } else {
            name
        };
        let nullable = name == "AMOUNT";
        layout[raw] = json!({"type":ty,"nullable":nullable});
        if !matches!(name, "_batch_id" | "revision") {
            columns[name] = raw.into();
        }
        let required = if nullable { "" } else { " NOT NULL" };
        ddl.push(format!("\"{raw}\" {ty}{required}"));
    }
    Format {
        table: format!("{source}_{schema}"),
        layout,
        columns,
        ddl: ddl.join(","),
    }
}

struct Target {
    ddl: Vec<String>,
    journal: Vec<String>,
    history: bool,
}

// The adapter attests these exact layouts before every publication.
// Quote slots verbatim. Each stable ID component and the revision
// appear in both the history contract and the physical row key.
fn target(definition: &Value, carrier: fn(&str) -> Option<&'static str>) -> Result<Target> {
    let history = definition["history"].is_object();
    let keys = definition["key"].as_array().ok_or("missing keys")?;
    let slots = definition["slots"].as_array().ok_or("missing slots")?;
    let exact = |name: &str| {
        slots
            .iter()
            .any(|slot| slot["name"] == name && slot["nullable"] == false)
    };
    if history {
        let contract = &definition["history"];
        let components = contract["key"].as_array().ok_or("history_state_key")?;
        require(
            contract["revision"] == "revision"
                && keys
                    .iter()
                    .eq(components.iter().chain([&contract["revision"]]))
                && keys.iter().all(|key| key.as_str().is_some_and(exact)),
            "history_state_key",
        )?;
    }
    let mut ddl = vec!["UPDATED_AT TIMESTAMP_TZ(9) NOT NULL".to_owned()];
    let mut journal = [
        "GENERATION VARCHAR NOT NULL",
        "VERSION NUMBER NOT NULL",
        "WAS_PRESENT BOOLEAN NOT NULL",
        "IS_PRESENT BOOLEAN NOT NULL",
    ]
    .map(str::to_owned)
    .to_vec();
    for slot in slots {
        let name = slot["name"].as_str().ok_or("slot name")?;
        require(
            (history
                && keys.contains(&slot["name"])
                && name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()))
                || name.bytes().all(|c| c == b'_' || c.is_ascii_uppercase()),
            "unexpected_slot",
        )?;
        let ty = carrier(slot["ty"].as_str().ok_or("slot type")?).ok_or("unsupported carrier")?;
        let key = keys.contains(&slot["name"]);
        let required = if slot["nullable"] == true && !key {
            ""
        } else {
            " NOT NULL"
        };
        ddl.push(format!("\"{name}\" {ty}{required}"));
        if key {
            journal.push(format!("\"key_{name}\" {ty}"));
        }
        journal.extend([
            format!("\"old_{name}\" {ty}"),
            format!("\"new_{name}\" {ty}"),
            format!("\"changed_{name}\" BOOLEAN"),
        ]);
    }
    Ok(Target {
        ddl,
        journal,
        history,
    })
}

impl Suite {
    pub(super) fn prepare(&mut self) -> Result<()> {
        require(
            self.scalar("SELECT CURRENT_SCHEMA()")? == self.schema,
            "wrong_schema",
        )?;
        fs::write(
            self.dir.join("typeql.json"),
            json!({"library":self.package}).to_string(),
        )?;
        let scope = json!({"connection":self.schema, "role":env::var("SNOWFLAKE_ROLE")?, "policy":"synthetic"});
        fs::write(self.dir.join("scope.json"), scope.to_string())?;
        fs::write(self.dir.join("model.lua"), model(&self.schema))?;
        for ddl in [
            "_TQ_APPROVALS(ID VARCHAR)",
            "_TQ_RUNS(RUN_SEQ NUMBER,TARGET VARCHAR,ADDRESS VARCHAR,GENERATION VARCHAR,VERSION NUMBER,PLAN_ID VARCHAR,PLAN VARCHAR,RECEIPT VARCHAR,WRITTEN BOOLEAN,STATE_HASH VARCHAR)",
            "BATCHES(SOURCE VARCHAR,BATCH_ID NUMBER,BREAKING BOOLEAN,PUBLISHED_AT TIMESTAMP_TZ(9),\"ROWS\" NUMBER,CONTENT_HASH VARCHAR, PRIMARY KEY(SOURCE,BATCH_ID))",
            "_TQ_DRAFTS(SOURCE VARCHAR,BATCH_ID NUMBER,BREAKING BOOLEAN,PUBLISHED_AT TIMESTAMP_TZ(9),\"ROWS\" NUMBER,CONTENT_HASH VARCHAR, PRIMARY KEY(SOURCE,BATCH_ID))",
            "SCHEMAS(SOURCE VARCHAR,SCHEMA_VERSION NUMBER,VERSION NUMBER,INPUT_TABLE VARCHAR,LAYOUT VARCHAR,\"COLUMNS\" VARCHAR)",
        ] {
            self.sql(&format!("CREATE TABLE {ddl}"))?;
        }
        for table in [
            "USER_HISTORY",
            "LIVE_USERS",
            "DEAL_HISTORY",
            "DEALS",
            "DEAL_IDS",
            "BUYER_TOTALS",
        ] {
            self.provision(table)?;
        }
        for (input, variants) in [("IN_USERS", 1), ("IN_DEALS", 2), ("REPLAY", 2)] {
            for version in 0..=variants {
                self.register(input, version, 10 + version)?;
            }
        }
        self.register("IN_DEALS", 1, 21)?;
        Ok(())
    }

    pub(super) fn provision(&mut self, table: &str) -> Result<()> {
        let mut command = self.cli();
        command.args([
            "refresh",
            &format!("dwh.{table}"),
            "--dialect",
            "snowflake",
            "--plan",
        ]);
        let report = self.invoke(command, 0)?;
        let definition = &report["plan"]["definition"];
        require(
            definition["address"]["table"] == table
                && definition["address"]["database"] == self.schema
                && local_addresses(&report["plan"], &self.schema),
            "static_definition",
        )?;
        let Target {
            ddl,
            journal,
            history,
        } = target(definition, self.backend.carrier)?;
        self.sql(&format!("CREATE TABLE {table}({})", ddl.join(",")))?;
        self.sql(&format!(
            "CREATE TABLE {table}_CHANGES({})",
            journal.join(",")
        ))?;
        self.tables
            .extend([table.to_owned(), format!("{table}_CHANGES")]);
        if history {
            let companion = format!("{table}__typeql_batches");
            self.sql(&format!("CREATE TABLE \"{companion}\"(GENERATION VARCHAR NOT NULL,BATCH_ID NUMBER NOT NULL,PUBLISHED_AT TIMESTAMP_TZ(9) NOT NULL,BREAKING BOOLEAN NOT NULL, \"ROWS\" NUMBER NOT NULL, CONTENT_HASH VARCHAR NOT NULL)"))?;
            self.tables.push(companion);
        }
        Ok(())
    }

    fn register(&self, source: &str, version: u64, schema: u64) -> Result<()> {
        let Format {
            table,
            layout,
            columns,
            ddl,
        } = format(source, version, schema);
        self.sql(&format!("CREATE TABLE {table}({ddl})"))?;
        self.publish(&format!("INSERT INTO SCHEMAS VALUES('{}.{source}',{schema},{version},'{table}','{layout}','{columns}')",self.schema))
    }

    // The test only submits synthetic literals. Publish the entire delivery
    // including all raw rows and registry parts in one coordinated transaction.
    pub(super) fn batch(&self, source: &str, n: u64, parts: &[(u64, &str)]) -> Result<()> {
        let mut hashes = vec![];
        let seconds = self
            .scalar("SELECT DATE_PART(epoch_second,CURRENT_TIMESTAMP())-60")?
            .parse::<u64>()?;
        let mut dml = vec![];
        for &(schema, values) in parts {
            let version = schema % 10;
            let Format { table, layout, .. } = format(source, version, schema);
            if !values.is_empty() {
                dml.push(format!("INSERT INTO {table} {values}"));
            }
            let hash = (self.backend.hash_sql)(&table, n, &layout.to_string())?;
            hashes.push(format!("SELECT {schema} AS S,N,DIGEST FROM ({hash})"));
        }
        dml.push(format!("INSERT INTO _TQ_DRAFTS SELECT '{}.{source}',{n},FALSE,TO_TIMESTAMP_TZ({seconds}123456789,9),COALESCE(SUM(N),0), LOWER(SHA2(COALESCE(LISTAGG(IFF(N>0,DIGEST,NULL),'') WITHIN GROUP (ORDER BY S),''),256)) FROM ({})",self.schema,hashes.join(" UNION ALL ")));
        self.publish(&dml.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contract_is_isolated_and_preserves_input_policies() {
        let lua = model("TQ_R9_A");
        assert_eq!(lua.matches("database = \"TQ_R9_A\"").count(), 8);
        for term in [
            "on_schema_change = \"stop\"",
            "revision = tq.Time",
            "V2:declare(\"discount\"",
            "dwh.BUYER_TOTALS",
            "table = \"IN_DEALS\"",
            "users.id = U.key.id.key[1]",
            "users.revision = U.revision",
            "states.id = H.key.id.key[1]",
            "states.revision = H.revision",
            "states.BATCH_ID = H.batch.batch_id",
            "states.BUYER_ID = H.buyer.id.key[1]",
            "keys.ID = identity.Deal.id.key[1]",
            "alive.ID = shop.User.id.key[1]",
        ] {
            assert!(lua.contains(term), "{term}");
        }
    }

    fn carrier(ty: &str) -> Option<&'static str> {
        Some(match ty {
            "int" => INT,
            "timestamp" => TS,
            "text" => "VARCHAR",
            "decimal" => "DECFLOAT",
            _ => return None,
        })
    }

    fn slot(name: &str, ty: &str, nullable: bool) -> Value {
        json!({"name": name, "ty": ty, "nullable": nullable, "formula": "f"})
    }

    fn users() -> Value {
        json!({
            "history": {"key": ["id"], "revision": "revision"},
            "key": ["id", "revision"],
            "slots": [
                slot("id", "int", false),
                slot("revision", "timestamp", false),
                slot("VERSION", "int", true),
                slot("NAME", "text", true),
            ],
        })
    }

    #[test]
    fn history_target_keeps_the_exact_state_key() {
        let Target {
            ddl,
            journal,
            history,
        } = target(&users(), carrier).unwrap();
        assert!(history);
        for column in [
            format!(r#""id" {INT} NOT NULL"#),
            format!(r#""revision" {TS} NOT NULL"#),
            format!(r#""VERSION" {INT}"#),
            "UPDATED_AT TIMESTAMP_TZ(9) NOT NULL".into(),
        ] {
            assert!(ddl.contains(&column), "{column}");
        }
        for column in [
            format!(r#""key_id" {INT}"#),
            format!(r#""key_revision" {TS}"#),
            format!(r#""old_revision" {TS}"#),
            r#""changed_id" BOOLEAN"#.into(),
        ] {
            assert!(journal.contains(&column), "{column}");
        }
        let mut upper = users();
        upper["key"] = json!(["ID", "revision"]);
        upper["slots"][0]["name"] = json!("ID");
        let mut nullable = users();
        nullable["slots"][1]["nullable"] = json!(true);
        let mut missing = users();
        missing["slots"].as_array_mut().unwrap().remove(1);
        let mut lower = users();
        lower["slots"][3]["name"] = json!("name");
        let mut derived = users();
        derived.as_object_mut().unwrap().remove("history");
        for definition in [upper, nullable, missing, lower, derived] {
            assert!(target(&definition, carrier).is_err(), "{definition}");
        }
    }

    #[test]
    fn history_journal_has_every_component_even_when_the_id_is_empty() {
        for roles in [vec![], vec!["region", "number"]] {
            let mut def = users();
            def["history"]["key"] = json!(roles);
            let mut key = roles.clone();
            key.push("revision");
            def["key"] = json!(key);
            let slots = def["slots"].as_array_mut().unwrap();
            slots.remove(0);
            slots.extend(roles.iter().map(|name| slot(name, "int", false)));
            let physical = target(&def, carrier).unwrap();
            assert_eq!(
                physical
                    .journal
                    .iter()
                    .filter(|s| s.starts_with("\"key_"))
                    .count(),
                key.len()
            );
            for role in key {
                assert!(physical
                    .journal
                    .iter()
                    .any(|s| s.starts_with(&format!("\"key_{role}\" "))));
            }
        }
    }

    #[test]
    fn derived_target_keeps_upper_case_slots() {
        let totals = json!({
            "key": ["BUYER_ID"],
            "slots": [slot("BUYER_ID", "int", true), slot("TOTAL", "decimal", true)],
        });
        let Target {
            ddl,
            journal,
            history,
        } = target(&totals, carrier).unwrap();
        assert!(!history);
        assert!(ddl.contains(&format!(r#""BUYER_ID" {INT} NOT NULL"#)));
        assert!(ddl.contains(&r#""TOTAL" DECFLOAT"#.to_owned()));
        assert!(journal.contains(&format!(r#""key_BUYER_ID" {INT}"#)));
    }

    #[test]
    fn format_change_is_separate_from_the_variant() {
        let first = format("IN_DEALS", 1, 11);
        let second = format("IN_DEALS", 1, 21);
        assert_eq!(second.columns["AMOUNT"], "PRICE");
        assert_eq!(first.layout["AMOUNT"], second.layout["PRICE"]);
        assert_eq!(second.layout["revision"]["nullable"], false);
        let deleted = format("IN_DEALS", 0, 10);
        assert_eq!(deleted.columns, json!({"id":"id"}));
        for column in ["id", "revision"] {
            assert!(deleted
                .ddl
                .contains(&format!(r#""{column}" {INT} NOT NULL"#)));
        }
        assert_eq!(format("IN_USERS", 1, 11).layout["revision"]["type"], TS);
    }
}
