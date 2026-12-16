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
keys.ID = identity.Deal.id
dwh.DEAL_IDS = keys
local alive = shop.User:materialized_as {{
    database = "{schema}", table = "LIVE_USERS", refresh = {{mode = "incremental"}},
}}
alive.ID = shop.User.id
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
            "_TQ_LOCK(REV NUMBER(38,0) NOT NULL)",
            "_TQ_APPROVALS(ID VARCHAR)",
            "_TQ_RUNS(REV NUMBER,TARGET VARCHAR,ADDRESS VARCHAR,GENERATION VARCHAR,VERSION NUMBER,PLAN_ID VARCHAR,PLAN VARCHAR,RECEIPT VARCHAR,WRITTEN BOOLEAN,STATE_HASH VARCHAR)",
            "BATCHES(SOURCE VARCHAR,BATCH_ID NUMBER,VERSION NUMBER,SCHEMA_VERSION NUMBER,KIND VARCHAR,BREAKING BOOLEAN,PUBLISHED_AT TIMESTAMP_TZ(9),PARTS VARCHAR,\"ROWS\" NUMBER,CONTENT_HASH VARCHAR)",
            "SCHEMAS(SOURCE VARCHAR,SCHEMA_VERSION NUMBER,VERSION NUMBER,INPUT_TABLE VARCHAR,LAYOUT VARCHAR,\"COLUMNS\" VARCHAR)",
        ] {
            self.sql(&format!("CREATE TABLE {ddl}"))?;
        }
        self.sql("INSERT INTO _TQ_LOCK VALUES(0)")?;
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
        let mut target = vec!["UPDATED_AT TIMESTAMP_TZ(9) NOT NULL".to_string()];
        let mut journal=vec!["GENERATION VARCHAR NOT NULL,VERSION NUMBER NOT NULL,WAS_PRESENT BOOLEAN NOT NULL,IS_PRESENT BOOLEAN NOT NULL".to_string()];
        let keys = definition["key"].as_array().ok_or("missing keys")?;
        for slot in definition["slots"].as_array().ok_or("missing slots")? {
            let name = slot["name"].as_str().ok_or("slot name")?;
            require(
                name.bytes().all(|c| c == b'_' || c.is_ascii_uppercase()),
                "unexpected_slot",
            )?;
            let ty = (self.backend.carrier)(slot["ty"].as_str().ok_or("slot type")?)
                .ok_or("unsupported carrier")?;
            let required = if slot["nullable"] == true && !keys.contains(&slot["name"]) {
                ""
            } else {
                " NOT NULL"
            };
            target.push(format!("{name} {ty}{required}"));
            if keys.contains(&slot["name"]) {
                journal.push(format!("\"key_{name}\" {ty}"));
            }
            journal.push(format!(
                "\"old_{name}\" {ty},\"new_{name}\" {ty},\"changed_{name}\" BOOLEAN"
            ));
        }
        self.sql(&format!("CREATE TABLE {table}({})", target.join(",")))?;
        self.sql(&format!(
            "CREATE TABLE {table}_CHANGES({})",
            journal.join(",")
        ))?;
        self.tables
            .extend([table.to_owned(), format!("{table}_CHANGES")]);
        if table.ends_with("_HISTORY") {
            let companion = format!("{table}__typeql_batches");
            self.sql(&format!("CREATE TABLE \"{companion}\"(GENERATION VARCHAR NOT NULL,BATCH_ID NUMBER NOT NULL,PUBLISHED_AT TIMESTAMP_TZ(9) NOT NULL,BREAKING BOOLEAN NOT NULL,KIND VARCHAR NOT NULL)"))?;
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
        let kind = if n == 1 { "snapshot" } else { "delta" };
        let mut versions = parts
            .iter()
            .map(|(schema, _)| schema % 10)
            .collect::<Vec<_>>();
        versions.sort();
        let versions = json!(versions);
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
            dml.push(format!(
                "INSERT INTO BATCHES SELECT '{}.{source}',{n},{version},{schema},'{kind}',FALSE,
                TO_TIMESTAMP_TZ({seconds}123456789,9),'{versions}',p.* FROM ({hash}) p",
                self.schema
            ));
        }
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
        ] {
            assert!(lua.contains(term), "{term}");
        }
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
