//! Pin the release visible to the reader. A report-only release may retain
//! a generation. Its first release is immutable and remains addressable by ID.
use super::{json, ApiError, ApiResult, CancellationToken, Snowflake, SnowflakeConfig, Value};
use typeql_protocol::{
    read_manifest::{ReadManifest, SnowflakeRoute},
    refresh::{AccessScope, SchemaProfile},
};

// Count before filtering by scope or profile. A second pointer with no release
// row or a second release row for another role must fail closed as well.
const ACTIVE: &str = "SELECT r.RELEASE, r.MANIFEST, r.ROUTE,
    CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()
    FROM (SELECT RELEASE, COUNT(*) OVER () AS POINTERS FROM TQ_SERVER_ACTIVE) a
    JOIN (SELECT RELEASE, MANIFEST, ROUTE, SCOPE, PROFILE,
                 COUNT(*) OVER (PARTITION BY RELEASE) AS COPIES FROM TQ_SERVER_RELEASES) r
    ON r.RELEASE=a.RELEASE
    WHERE a.POINTERS=1 AND r.COPIES=1 AND r.SCOPE=? AND r.PROFILE='snowflake' LIMIT 2";

fn openings(n: usize) -> String {
    let ids = vec!["?"; n].join(",");
    format!(
        "SELECT RELEASE, MANIFEST, ROUTE,
    CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE()
    FROM (SELECT RELEASE, MANIFEST, ROUTE, SCOPE, PROFILE,
                 COUNT(*) OVER (PARTITION BY RELEASE) AS COPIES FROM TQ_SERVER_RELEASES) r
    WHERE COPIES=1 AND SCOPE=? AND PROFILE='snowflake' AND RELEASE IN ({ids})"
    )
}

fn invalid() -> ApiError {
    ApiError::new(
        503,
        "Cannot confirm a unique Snowflake release and generation",
    )
}

struct Opened {
    manifest: ReadManifest,
    route: SnowflakeRoute,
}

fn decode(rows: Value, config: &SnowflakeConfig, scope: &AccessScope) -> ApiResult<Opened> {
    let [row] = rows.as_array().ok_or_else(invalid)?.as_slice() else {
        return Err(invalid());
    };
    decode_row(row, config, scope, true)
}

fn decode_row(
    row: &Value,
    config: &SnowflakeConfig,
    scope: &AccessScope,
    current: bool,
) -> ApiResult<Opened> {
    if row[3] != config.database || row[4] != config.schema || row[5] != scope.role {
        return Err(invalid());
    }
    let manifest: ReadManifest =
        serde_json::from_str(row[1].as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    if row[0] != manifest.release {
        return Err(invalid());
    }
    let route: SnowflakeRoute =
        serde_json::from_str(row[2].as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    manifest
        .validate(
            scope,
            SchemaProfile::Snowflake,
            if current {
                typeql_core::ENGINE_HASH
            } else {
                &manifest.sdk
            },
            &config.database,
        )
        .and_then(|_| route.check_bindings(&manifest, &config.database, &config.schema))
        .map_err(|reason| ApiError::new(503, reason))?;
    Ok(Opened { manifest, route })
}

impl Opened {
    fn predecessors(&self, mut older: Vec<Self>) -> ApiResult<Vec<ReadManifest>> {
        let ids = &self.route.predecessors;
        if ids.len() != older.len() {
            return Err(invalid());
        }
        older.sort_by_key(|r| r.route.predecessors.len());
        let mut schemas = std::collections::BTreeSet::from([
            &self.route.reader_schema,
            &self.route.writer_schema,
        ]);
        for (i, previous) in older.iter().enumerate() {
            let route = &previous.route;
            if previous.manifest.release != ids[i]
                || route.generation != ids[i]
                || route.predecessors != ids[..i]
                || route.source_schema != self.route.source_schema
                || route.named_tables != self.route.named_tables
                || if route.named_tables {
                    route.reader_schema != self.route.reader_schema
                        || route.writer_schema != self.route.writer_schema
                } else {
                    !schemas.insert(&route.reader_schema) || !schemas.insert(&route.writer_schema)
                }
            {
                return Err(invalid());
            }
        }
        // Named slots never move a logical name. The complete chain above
        // is still checked, but no retired address is eligible for relocation.
        if self.route.named_tables {
            // A retained address must survive unchanged through each
            // opening. An older retired slot alone is never authorization.
            let mut last: Option<&ReadManifest> = None;
            for step in older.iter().chain([self]) {
                for b in step.manifest.bindings.iter().filter(|b| b.managed) {
                    let own = typeql_protocol::read_manifest::generation_table(
                        &step.route.generation,
                        &b.address.table,
                    )
                    .map_err(|_| invalid())?;
                    if b.physical.table != own
                        && !last
                            .is_some_and(|p| p.sdk == step.manifest.sdk && p.bindings.contains(b))
                    {
                        return Err(invalid());
                    }
                }
                last = Some(&step.manifest);
            }
            return Ok(Vec::new());
        }
        Ok(older
            .into_iter()
            .map(|r| r.manifest)
            .filter(|m| m.sdk == typeql_core::ENGINE_HASH)
            .collect())
    }

    fn verify_original(&self, first: &Self) -> ApiResult<()> {
        if self.route != first.route
            || self.route.generation != first.manifest.release
            || self
                .manifest
                .bindings
                .iter()
                .filter(|b| b.managed)
                .any(|b| !first.manifest.bindings.contains(b))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Snowflake {
    pub(super) async fn pinned_release(
        &self,
        scope: &AccessScope,
        cancel: CancellationToken,
    ) -> ApiResult<Value> {
        let bindings = json!({"1":{"type":"TEXT","value":serde_json::to_string(scope).map_err(ApiError::internal)?}});
        let rows = self
            .statement(ACTIVE, bindings.clone(), None, cancel.clone())
            .await?;
        let active = decode(rows, &self.config, scope)?;
        if active.manifest.release != active.route.generation {
            // Never consult the active pointer again. The writer retains the
            // opening row and its views even if another release has opened.
            let mut query = bindings.clone();
            query["2"] = json!({"type":"TEXT","value":active.route.generation});
            let rows = self
                .statement(&openings(1), query, None, cancel.clone())
                .await?;
            active.verify_original(&decode(rows, &self.config, scope)?)?;
        }
        // Reading an unrelated opening on an older SDK must not invalidate
        // this release. Offer only independently verified predecessor rows.
        let mut predecessors = Vec::new();
        for ids in active.route.predecessors.chunks(64) {
            let mut query = bindings.clone();
            for (i, id) in ids.iter().enumerate() {
                query[(i + 2).to_string()] = json!({"type":"TEXT","value":id});
            }
            let rows = self
                .statement(&openings(ids.len()), query, None, cancel.clone())
                .await?;
            for row in rows.as_array().ok_or_else(invalid)? {
                predecessors.push(decode_row(row, &self.config, scope, false)?);
            }
        }
        let predecessors = active.predecessors(predecessors)?;
        Ok(json!({"manifest":active.manifest,"predecessors":predecessors}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use typeql_protocol::{
        read_manifest::{ReadBinding, VERSION},
        refresh::Address,
    };

    // The metadata selects only use ordinary relational operations. Supply
    // session constants to exercise their actual cardinality checks locally.
    fn rows<const N: usize>(db: &Connection, statement: &str, values: [&str; N]) -> Value {
        let sql = statement
            .replace("CURRENT_DATABASE()", "'DB'")
            .replace("CURRENT_SCHEMA()", "'CONTROL'")
            .replace("CURRENT_ROLE()", "'reader'");
        let mut stmt = db.prepare(&sql).unwrap();
        let data = stmt
            .query_map(rusqlite::params_from_iter(values), |row| {
                (0..6)
                    .map(|i| row.get::<_, String>(i))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        json!(data)
    }

    #[test]
    fn ambiguous_metadata_cannot_be_hidden_by_the_scope_or_profile_filter() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE TQ_SERVER_ACTIVE(RELEASE TEXT);
            CREATE TABLE TQ_SERVER_RELEASES(RELEASE TEXT,MANIFEST TEXT,SCOPE TEXT,PROFILE TEXT,ROUTE TEXT);
            INSERT INTO TQ_SERVER_ACTIVE VALUES('current');
            INSERT INTO TQ_SERVER_RELEASES VALUES ('current','m','reader','snowflake','r');").unwrap();
        let active = || rows(&db, ACTIVE, ["reader"]);
        let original = || rows(&db, &openings(1), ["reader", "current"]);
        assert_eq!(
            active(),
            json!([["current", "m", "r", "DB", "CONTROL", "reader"]])
        );
        assert_eq!(active(), original());
        db.execute("INSERT INTO TQ_SERVER_ACTIVE VALUES('dangling')", [])
            .unwrap();
        assert_eq!(active(), json!([]));
        assert_eq!(original()[0][0], "current");
        db.execute("DELETE FROM TQ_SERVER_ACTIVE WHERE RELEASE='dangling'", [])
            .unwrap();
        db.execute(
            "INSERT INTO TQ_SERVER_RELEASES VALUES ('current','m','other','sqlite','r')",
            [],
        )
        .unwrap();
        assert_eq!(active(), json!([]));
        assert_eq!(original(), json!([]));
    }

    #[test]
    fn reuse_checks_the_original_mapping_and_the_physical_database() {
        let scope = AccessScope {
            connection: "account".into(),
            role: "reader".into(),
            policy: "sales".into(),
        };
        let config = SnowflakeConfig {
            database: "DB".into(),
            schema: "CONTROL".into(),
            role: scope.role.clone(),
            ..Default::default()
        };
        let route = SnowflakeRoute {
            named_tables: false,
            generation: "initial".into(),
            writer_schema: "DATA_1".into(),
            reader_schema: "READ_1".into(),
            source_schema: "RAW".into(),
            predecessors: vec![],
        };
        let initial = ReadManifest {
            version: VERSION,
            sdk: typeql_core::ENGINE_HASH.into(),
            scope: scope.clone(),
            profile: SchemaProfile::Snowflake,
            release: "initial".into(),
            commit: "base".into(),
            bindings: vec![ReadBinding {
                readers: Default::default(),
                name: "dwh.SALES".into(),
                address: Address {
                    database: "DB.DATA_1".into(),
                    table: "SALES".into(),
                },
                physical: Address {
                    database: "READ_1".into(),
                    table: "SALES".into(),
                },
                managed: true,
                population: "daily".into(),
                definition: "sales".into(),
                equations: Default::default(),
                max_lag: None,
            }],
        };
        let open = |m: &ReadManifest, r: &SnowflakeRoute| {
            decode(
                json!([[
                    m.release,
                    serde_json::to_string(m).unwrap(),
                    serde_json::to_string(r).unwrap(),
                    "DB",
                    "CONTROL",
                    "reader"
                ]]),
                &config,
                &scope,
            )
        };
        let named = |id: String, predecessors: Vec<String>| {
            let mut r = route.clone();
            r.named_tables = true;
            r.writer_schema = "B.DATA_1".into();
            r.source_schema = "A.RAW".into();
            r.reader_schema = config.schema.clone();
            r.generation = id.clone();
            r.predecessors = predecessors;
            let mut m = initial.clone();
            m.release = id.clone();
            m.bindings[0].address.database = r.writer_schema.clone();
            m.bindings[0].physical = Address {
                database: config.schema.clone(),
                table: format!("TQ_{id}__SALES"),
            };
            open(&m, &r).unwrap()
        };
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        let mut kept = named(b.clone(), vec![a.clone()]);
        kept.manifest.bindings[0].physical.table = format!("TQ_{a}__SALES");
        assert!(kept.predecessors(vec![named(a.clone(), vec![])]).is_ok());
        kept.manifest.bindings[0].population.push('x');
        assert!(kept.predecessors(vec![named(a.clone(), vec![])]).is_err());
        let current = named(b, vec![a.clone()]);
        assert!(current.predecessors(vec![]).is_err());
        assert!(current
            .predecessors(vec![named(a, vec![])])
            .unwrap()
            .is_empty());
        let first = open(&initial, &route).unwrap();
        let mut latest = initial.clone();
        latest.release = "later".into();
        latest.bindings[0].address.database = "DATA_2".into();
        latest.bindings[0].physical.database = "READ_2".into();
        let mut second = SnowflakeRoute {
            named_tables: false,
            generation: "later".into(),
            writer_schema: "DATA_2".into(),
            reader_schema: "READ_2".into(),
            source_schema: "RAW".into(),
            predecessors: vec!["initial".into()],
        };
        let chain = || vec![open(&initial, &route).unwrap()];
        assert_eq!(
            open(&latest, &second)
                .unwrap()
                .predecessors(chain())
                .unwrap(),
            [initial.clone()]
        );
        assert!(open(&latest, &second)
            .unwrap()
            .predecessors(vec![])
            .is_err());
        let mut collision = second.clone();
        collision.writer_schema = "READ_1".into();
        let mut newer = latest.clone();
        newer.bindings[0].address.database = "READ_1".into();
        assert!(open(&newer, &collision)
            .unwrap()
            .predecessors(chain())
            .is_err());
        let mut ordinary = latest.clone();
        ordinary.bindings[0].managed = false;
        for (db, table) in [
            ("DB.READ_1", "SALES"),
            ("READ_1", "SALES__typeql_batches"),
            ("CONTROL", "SECRETS"),
            ("OTHER.RAW", "SALES"),
            ("RAW", "SALES"),
        ] {
            let address = Address {
                database: db.into(),
                table: table.into(),
            };
            ordinary.bindings[0].address = address.clone();
            ordinary.bindings[0].physical = address;
            assert_eq!(open(&ordinary, &second).is_ok(), db == "RAW");
        }
        second.predecessors.insert(0, "missing".into());
        assert!(open(&latest, &second)
            .unwrap()
            .predecessors(chain())
            .is_err());
        second.predecessors.push("later".into());
        assert!(open(&latest, &second).is_err());
        let mut report = initial.clone();
        report.release = "report".into();
        report.commit = "next".into();
        open(&report, &route)
            .unwrap()
            .verify_original(&first)
            .unwrap();
        for (database, table) in [
            ("READ_2", "SALES"),
            ("OTHER.READ_1", "SALES"),
            ("READ_1", "OTHER"),
            ("READ_1", "SALES__typeql_batches"),
        ] {
            let mut bad = report.clone();
            bad.bindings[0].physical = Address {
                database: database.into(),
                table: table.into(),
            };
            assert!(open(&bad, &route).is_err());
        }
        let mut changed = report.clone();
        changed.bindings[0].physical.database = "READ_2".into();
        let mut moved = route.clone();
        moved.reader_schema = "READ_2".into();
        assert!(open(&changed, &moved)
            .unwrap()
            .verify_original(&first)
            .is_err());
        report.bindings[0].population = "weekly".into();
        assert!(open(&report, &route)
            .unwrap()
            .verify_original(&first)
            .is_err());
    }
}
