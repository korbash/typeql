//! Snowflake execution limits: the project's `typeql.json` `execution` section,
//! overridden by the SNOWFLAKE_* variables of the environment files and process.
use super::{ApiError, ApiResult};
use serde_json::{json, value::RawValue, Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

/// Largest statement timeout Snowflake accepts (seven days).
pub const SNOWFLAKE_MAX_TIMEOUT: u64 = 604_800;
/// Time reserved after the statement limit for polling and fetching results.
pub const FETCH_ALLOWANCE_SECONDS: u64 = 5;
const MAX_REQUEST_TIMEOUT: u64 = 3_600;

struct Key {
    name: &'static str,
    env: &'static str,
    default: u64,
    min: u64,
    max: u64,
}
const KEYS: [Key; 5] = [
    Key {
        name: "statement_timeout_seconds",
        env: "SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS",
        default: 120,
        min: 1,
        max: SNOWFLAKE_MAX_TIMEOUT,
    },
    Key {
        name: "wait_timeout_seconds",
        env: "SNOWFLAKE_WAIT_TIMEOUT_SECONDS",
        default: 180,
        min: 1,
        // The largest wait any consistent statement and request limit can require.
        max: SNOWFLAKE_MAX_TIMEOUT + MAX_REQUEST_TIMEOUT + FETCH_ALLOWANCE_SECONDS,
    },
    Key {
        name: "request_timeout_seconds",
        env: "SNOWFLAKE_REQUEST_TIMEOUT_SECONDS",
        default: 10,
        min: 1,
        max: MAX_REQUEST_TIMEOUT,
    },
    Key {
        name: "attempts",
        env: "SNOWFLAKE_ATTEMPTS",
        default: 3,
        min: 1,
        max: 10,
    },
    Key {
        name: "max_rows",
        env: "SNOWFLAKE_MAX_ROWS",
        default: 2000,
        min: 1,
        max: 100_000,
    },
];
/// Environment variable names of the execution limits.
pub const ENVIRONMENT: [&str; 5] = [
    KEYS[0].env,
    KEYS[1].env,
    KEYS[2].env,
    KEYS[3].env,
    KEYS[4].env,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limit {
    pub value: u64,
    /// `default`, `typeql.json`, an environment file name or `environment`.
    pub source: String,
}
impl Limit {
    fn describe(&self) -> String {
        format!("{} ({})", self.value, self.source)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionLimits {
    pub statement_timeout_seconds: Limit,
    pub wait_timeout_seconds: Limit,
    pub request_timeout_seconds: Limit,
    pub attempts: Limit,
    pub max_rows: Limit,
}
impl Default for ExecutionLimits {
    fn default() -> Self {
        Self::resolve(None, &HashMap::new()).expect("default execution limits are consistent")
    }
}
fn invalid(label: &str, source: &str, key: &Key) -> ApiError {
    ApiError::new(
        500,
        format!(
            "Некорректная настройка {label} ({source}): ожидается целое число от {} до {}",
            key.min, key.max
        ),
    )
}
/// Plain decimal digits without a sign or leading zeros, as in typeql.json.
fn decimal(value: &str) -> Option<u64> {
    let canonical = !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && (value == "0" || !value.starts_with('0'));
    canonical.then(|| value.parse().ok()).flatten()
}
impl ExecutionLimits {
    /// `project` is the `execution` section of typeql.json as written; every
    /// value in it is checked even when an environment variable overrides it.
    /// A present value must be valid in every source; only absence selects
    /// the next source.
    pub fn resolve(
        project: Option<&RawValue>,
        environment: &HashMap<String, (String, &'static str)>,
    ) -> ApiResult<Self> {
        let section = project
            .map(|section| {
                section
                    .get()
                    .starts_with('{')
                    .then(|| {
                        serde_json::from_str::<BTreeMap<String, &RawValue>>(section.get()).ok()
                    })
                    .flatten()
                    .ok_or_else(|| {
                        ApiError::new(
                            500,
                            "Некорректная настройка execution (typeql.json): ожидается объект",
                        )
                    })
            })
            .transpose()?;
        let section = section.as_ref();
        if let Some(field) = section
            .into_iter()
            .flat_map(|section| section.keys())
            .find(|field| KEYS.iter().all(|key| key.name != field.as_str()))
        {
            return Err(ApiError::new(
                500,
                format!(
                    "Неизвестная настройка execution.{field} (typeql.json): допустимы {}",
                    KEYS.map(|key| key.name).join(", ")
                ),
            ));
        }
        let mut limits = Vec::with_capacity(KEYS.len());
        for key in &KEYS {
            let configured = section
                .and_then(|section| section.get(key.name))
                .map(|value| {
                    // A number no JSON value holds (1e400) is invalid like any other.
                    serde_json::from_str::<Value>(value.get())
                        .ok()
                        .and_then(|value| value.as_u64())
                        .filter(|n| (key.min..=key.max).contains(n))
                        .ok_or_else(|| {
                            invalid(&format!("execution.{}", key.name), "typeql.json", key)
                        })
                })
                .transpose()?;
            let limit = if let Some((value, source)) = environment.get(key.env) {
                let value = decimal(value)
                    .filter(|n| (key.min..=key.max).contains(n))
                    .ok_or_else(|| invalid(key.env, source, key))?;
                Limit {
                    value,
                    source: (*source).into(),
                }
            } else if let Some(value) = configured {
                Limit {
                    value,
                    source: "typeql.json".into(),
                }
            } else {
                Limit {
                    value: key.default,
                    source: "default".into(),
                }
            };
            limits.push(limit);
        }
        let mut limits = limits.into_iter();
        let mut next = || limits.next().unwrap();
        let result = Self {
            statement_timeout_seconds: next(),
            wait_timeout_seconds: next(),
            request_timeout_seconds: next(),
            attempts: next(),
            max_rows: next(),
        };
        let needed = result.statement_timeout_seconds.value
            + result.request_timeout_seconds.value
            + FETCH_ALLOWANCE_SECONDS;
        if result.wait_timeout_seconds.value < needed {
            return Err(ApiError::new(
                500,
                format!(
                    "Несогласованные настройки выполнения: wait_timeout_seconds = {} должен быть не меньше statement_timeout_seconds + request_timeout_seconds + {FETCH_ALLOWANCE_SECONDS} = {needed} (statement_timeout_seconds = {}, request_timeout_seconds = {})",
                    result.wait_timeout_seconds.describe(),
                    result.statement_timeout_seconds.describe(),
                    result.request_timeout_seconds.describe(),
                ),
            ));
        }
        Ok(result)
    }
    fn entries(&self) -> [(&'static str, &Limit); 5] {
        [
            (KEYS[0].name, &self.statement_timeout_seconds),
            (KEYS[1].name, &self.wait_timeout_seconds),
            (KEYS[2].name, &self.request_timeout_seconds),
            (KEYS[3].name, &self.attempts),
            (KEYS[4].name, &self.max_rows),
        ]
    }
    /// Effective values in key order, for service revisions.
    pub fn values(&self) -> [u64; 5] {
        self.entries().map(|(_, limit)| limit.value)
    }
    /// `{key: {value, source}}` as printed by `typeql doctor`.
    pub fn doctor(&self) -> Value {
        let mut result = Map::new();
        for (name, limit) in self.entries() {
            result.insert(
                name.into(),
                json!({"value": limit.value, "source": limit.source}),
            );
        }
        Value::Object(result)
    }
    pub fn wait_timeout(&self) -> Duration {
        Duration::from_secs(self.wait_timeout_seconds.value)
    }
    pub fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.request_timeout_seconds.value)
    }
    pub fn attempts(&self) -> usize {
        self.attempts.value as usize
    }
    pub fn max_rows(&self) -> usize {
        self.max_rows.value as usize
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings::Settings;
    use super::*;
    use std::{fs, path::PathBuf};
    struct Project(PathBuf);
    impl Project {
        fn new(descriptor: Value) -> Self {
            let root =
                std::env::temp_dir().join(format!("typeql-execution-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(root.join("web")).unwrap();
            fs::write(root.join("typeql.json"), descriptor.to_string()).unwrap();
            Self(root)
        }
        fn settings(&self, process: &[(&str, &str)]) -> ApiResult<Settings> {
            Settings::with_environment(
                &self.0,
                process
                    .iter()
                    .map(|(k, v)| ((*k).into(), (*v).into()))
                    .collect(),
            )
        }
    }
    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn limit(value: u64, source: &str) -> Limit {
        Limit {
            value,
            source: source.into(),
        }
    }

    #[test]
    fn defaults_are_the_previous_constants() {
        let project = Project::new(json!({}));
        let limits = project.settings(&[]).unwrap().execution;
        assert_eq!(
            limits.doctor(),
            json!({
                "statement_timeout_seconds": {"value": 120, "source": "default"},
                "wait_timeout_seconds": {"value": 180, "source": "default"},
                "request_timeout_seconds": {"value": 10, "source": "default"},
                "attempts": {"value": 3, "source": "default"},
                "max_rows": {"value": 2000, "source": "default"}
            })
        );
        assert_eq!(limits, ExecutionLimits::default());
        let manifest: Value = serde_json::from_str(include_str!("../../../sdk.json")).unwrap();
        let published = limits
            .doctor()
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, limit)| (key.clone(), limit["value"].clone()))
            .collect::<Map<_, _>>();
        assert_eq!(
            manifest["configuration"]["execution"],
            Value::Object(published),
            "sdk.json publishes the defaults"
        );
        assert_eq!(limits.wait_timeout(), Duration::from_secs(180));
        assert_eq!(limits.request_timeout(), Duration::from_secs(10));
    }

    #[test]
    fn environment_files_and_process_override_typeql_json_in_order() {
        let project = Project::new(json!({"execution": {
            "statement_timeout_seconds": 300, "wait_timeout_seconds": 400,
            "request_timeout_seconds": 20, "attempts": 2, "max_rows": 50
        }}));
        let limits = project.settings(&[]).unwrap().execution;
        assert_eq!(limits.statement_timeout_seconds, limit(300, "typeql.json"));
        assert_eq!(limits.max_rows, limit(50, "typeql.json"));
        fs::write(
            project.0.join("web/.env"),
            "SNOWFLAKE_MAX_ROWS=60\nSNOWFLAKE_ATTEMPTS=4\n",
        )
        .unwrap();
        fs::write(project.0.join(".env.local"), "SNOWFLAKE_MAX_ROWS=70\n").unwrap();
        let limits = project.settings(&[]).unwrap().execution;
        assert_eq!(limits.max_rows, limit(70, ".env.local"));
        assert_eq!(limits.attempts, limit(4, "web/.env"));
        let limits = project
            .settings(&[("SNOWFLAKE_MAX_ROWS", "80")])
            .unwrap()
            .execution;
        assert_eq!(limits.max_rows, limit(80, "environment"));
        assert_eq!(limits.attempts, limit(4, "web/.env"));
        assert_eq!(limits.values(), [300, 400, 20, 4, 80]);
    }

    #[test]
    fn every_present_value_follows_one_rule_and_the_error_names_the_key() {
        let rows = |label: &str| {
            format!("Некорректная настройка {label}: ожидается целое число от 1 до 100000")
        };
        let section = "Некорректная настройка execution (typeql.json): ожидается объект";
        // A present value is checked in typeql.json, an environment file and
        // the process alike: absence alone selects the next source.
        for (descriptor, expected) in [
            (r#"{"execution": null}"#, section.to_owned()),
            (r#"{"execution": "50"}"#, section.to_owned()),
            (
                r#"{"execution": {"max_rows": null}}"#,
                rows("execution.max_rows (typeql.json)"),
            ),
            (
                r#"{"execution": {"max_rows": 1e400}}"#,
                rows("execution.max_rows (typeql.json)"),
            ),
            (
                r#"{"execution": {"max_rows": -1e400}}"#,
                rows("execution.max_rows (typeql.json)"),
            ),
            (
                r#"{"execution": {"max_rows": 5e1}}"#,
                rows("execution.max_rows (typeql.json)"),
            ),
        ] {
            let project = Project::new(json!({}));
            fs::write(project.0.join("typeql.json"), descriptor).unwrap();
            assert_eq!(
                project.settings(&[]).err().map(|error| error.message),
                Some(expected),
                "{descriptor}"
            );
        }
        let project = Project::new(json!({"execution": {"max_rows": 50}}));
        for value in ["", " ", " 50", "50 ", "\t50", "+50", "050", "5e1", "50.0"] {
            assert_eq!(
                project
                    .settings(&[("SNOWFLAKE_MAX_ROWS", value)])
                    .err()
                    .map(|error| error.message),
                Some(rows("SNOWFLAKE_MAX_ROWS (environment)")),
                "{value:?}"
            );
        }
        fs::write(project.0.join(".env.local"), "SNOWFLAKE_MAX_ROWS=\n").unwrap();
        assert_eq!(
            project.settings(&[]).err().map(|error| error.message),
            Some(rows("SNOWFLAKE_MAX_ROWS (.env.local)"))
        );
        fs::write(project.0.join(".env.local"), "SNOWFLAKE_MAX_ROWS=60\n").unwrap();
        assert_eq!(
            project.settings(&[]).unwrap().execution.max_rows,
            limit(60, ".env.local")
        );
    }

    #[test]
    fn invalid_values_name_the_key_and_source() {
        for (descriptor, process, expected) in [
            (
                json!({"execution": {"statement_timeout_seconds": 0}}),
                vec![],
                "Некорректная настройка execution.statement_timeout_seconds (typeql.json): ожидается целое число от 1 до 604800",
            ),
            (
                json!({"execution": {"attempts": -1}}),
                vec![],
                "Некорректная настройка execution.attempts (typeql.json): ожидается целое число от 1 до 10",
            ),
            (
                json!({}),
                vec![("SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS", "604801")],
                "Некорректная настройка SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS (environment): ожидается целое число от 1 до 604800",
            ),
            (
                json!({}),
                vec![("SNOWFLAKE_MAX_ROWS", "1.5")],
                "Некорректная настройка SNOWFLAKE_MAX_ROWS (environment): ожидается целое число от 1 до 100000",
            ),
            (
                json!({}),
                vec![("SNOWFLAKE_REQUEST_TIMEOUT_SECONDS", "0")],
                "Некорректная настройка SNOWFLAKE_REQUEST_TIMEOUT_SECONDS (environment): ожидается целое число от 1 до 3600",
            ),
        ] {
            let project = Project::new(descriptor);
            let error = project.settings(&process).err().unwrap();
            assert_eq!((error.status, error.message.as_str()), (500, expected));
        }
        let project = Project::new(json!({}));
        fs::write(
            project.0.join("web/.env.local"),
            "SNOWFLAKE_WAIT_TIMEOUT_SECONDS=soon\n",
        )
        .unwrap();
        assert_eq!(
            project.settings(&[]).err().unwrap().message,
            "Некорректная настройка SNOWFLAKE_WAIT_TIMEOUT_SECONDS (web/.env.local): ожидается целое число от 1 до 608405"
        );
    }

    #[test]
    fn inconsistent_wait_limit_is_rejected_with_every_source() {
        let project = Project::new(json!({"execution": {"statement_timeout_seconds": 300}}));
        assert_eq!(
            project.settings(&[]).err().unwrap().message,
            "Несогласованные настройки выполнения: wait_timeout_seconds = 180 (default) должен быть не меньше statement_timeout_seconds + request_timeout_seconds + 5 = 315 (statement_timeout_seconds = 300 (typeql.json), request_timeout_seconds = 10 (default))"
        );
        fs::write(
            project.0.join(".env"),
            "SNOWFLAKE_WAIT_TIMEOUT_SECONDS=314\n",
        )
        .unwrap();
        assert_eq!(
            project.settings(&[("SNOWFLAKE_REQUEST_TIMEOUT_SECONDS", "10")]).err().unwrap().message,
            "Несогласованные настройки выполнения: wait_timeout_seconds = 314 (.env) должен быть не меньше statement_timeout_seconds + request_timeout_seconds + 5 = 315 (statement_timeout_seconds = 300 (typeql.json), request_timeout_seconds = 10 (environment))"
        );
        let limits = project
            .settings(&[("SNOWFLAKE_WAIT_TIMEOUT_SECONDS", "315")])
            .unwrap()
            .execution;
        assert_eq!(limits.wait_timeout_seconds, limit(315, "environment"));
    }

    #[test]
    fn execution_belongs_to_the_resolved_project_descriptor() {
        let project = Project::new(json!({}));
        fs::write(
            project.0.join("typeql.local.json"),
            json!({"execution": {"max_rows": 10}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            crate::workspace::Workspace::load(&project.0).unwrap_err(),
            "Declare execution in the project's typeql.json, not typeql.local.json"
        );
        let redirect = Project::new(json!({"project": "inner", "execution": {"max_rows": 10}}));
        fs::create_dir_all(redirect.0.join("inner")).unwrap();
        assert_eq!(
            crate::workspace::Workspace::load(&redirect.0).unwrap_err(),
            "execution must be declared in the resolved project's typeql.json, not in a redirect"
        );
        fs::write(
            redirect.0.join("typeql.json"),
            json!({"project": "inner"}).to_string(),
        )
        .unwrap();
        fs::write(
            redirect.0.join("inner/typeql.json"),
            json!({"execution": {"max_rows": 10}}).to_string(),
        )
        .unwrap();
        let limits = redirect.settings(&[]).unwrap().execution;
        assert_eq!(limits.max_rows, limit(10, "typeql.json"));
    }
}
