use super::{execution::ExecutionLimits, ApiError, ApiResult};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Default)]
pub struct SnowflakeConfig {
    pub account: String,
    pub user: String,
    pub database: String,
    pub schema: String,
    pub warehouse: String,
    pub role: String,
    pub private_key: String,
    pub passphrase: String,
}
#[derive(Clone)]
pub struct Settings {
    pub root: PathBuf,
    pub library: PathBuf,
    pub port: u16,
    pub preview_dir: PathBuf,
    pub static_dir: PathBuf,
    pub snowflake: SnowflakeConfig,
    pub read_scope: Option<typeql_protocol::refresh::AccessScope>,
    pub snowflake_owner: Option<PathBuf>,
    pub read_sqlite: Option<PathBuf>,
    pub read_raw_sqlite: Option<PathBuf>,
    pub execution: ExecutionLimits,
}
/// Files read after the project's typeql.json, lowest precedence first; the process
/// environment (source `environment`) overrides all of them.
pub const ENVIRONMENT_FILES: [&str; 4] = ["web/.env", "web/.env.local", ".env", ".env.local"];
/// Connection settings inherited by the standalone Explorer process.
pub const ENVIRONMENT_VARIABLES: [&str; 19] = [
    "TYPEQL_READ_RAW_SQLITE",
    "TYPEQL_READ_SCOPE",
    "TYPEQL_READ_SQLITE",
    "TYPEQL_SNOWFLAKE_OWNER",
    "PORT",
    "TYPEQL_PREVIEW_DIR",
    "SNOWFLAKE_ACCOUNT",
    "SNOWFLAKE_USER",
    "SNOWFLAKE_DATABASE",
    "SNOWFLAKE_SCHEMA",
    "SNOWFLAKE_WAREHOUSE",
    "SNOWFLAKE_ROLE",
    "SNOWFLAKE_PRIVATE_KEY",
    "SNOWFLAKE_PRIVATE_KEY_PASSPHRASE",
    "SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS",
    "SNOWFLAKE_WAIT_TIMEOUT_SECONDS",
    "SNOWFLAKE_REQUEST_TIMEOUT_SECONDS",
    "SNOWFLAKE_ATTEMPTS",
    "SNOWFLAKE_MAX_ROWS",
];
/// Effective variables with the source that supplied each value.
pub fn environment(
    root: &Path,
    process: HashMap<String, String>,
) -> ApiResult<HashMap<String, (String, &'static str)>> {
    let mut env = HashMap::new();
    for name in ENVIRONMENT_FILES {
        let unreadable =
            |reason: String| ApiError::new(500, format!("Не удалось прочитать {name}: {reason}"));
        match fs::read(root.join(name)) {
            Ok(bytes) => {
                let source = String::from_utf8(bytes)
                    .map_err(|_| unreadable("файл не в кодировке UTF-8".into()))?;
                env.extend(
                    parse_env(&source)
                        .map_err(unreadable)?
                        .into_iter()
                        .map(|(key, value)| (key, (value, name))),
                )
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) if root.join(name).is_dir() => {
                return Err(unreadable("это каталог, а не файл".into()))
            }
            Err(e) => return Err(unreadable(e.to_string())),
        }
    }
    env.extend(
        process
            .into_iter()
            .map(|(key, value)| (key, (value, "environment"))),
    );
    Ok(env)
}
pub fn resolve(root: &Path, path: impl AsRef<Path>) -> PathBuf {
    let mut result = PathBuf::new();
    for component in root.join(path).components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            other => result.push(other.as_os_str()),
        }
    }
    result
}
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
impl Settings {
    pub fn load(root: &Path) -> ApiResult<Self> {
        Self::with_environment(root, std::env::vars().collect())
    }
    pub fn with_environment(root: &Path, environment: HashMap<String, String>) -> ApiResult<Self> {
        let workspace = crate::workspace::Workspace::load(root).map_err(ApiError::internal)?;
        let project = workspace
            .execution()
            .map_err(|error| ApiError::new(500, error))?;
        let root = workspace.root;
        let library = workspace.library;
        // Only the launching process may select the approved slot manifest.
        // A project's dotenv files cannot select this route.
        let snowflake_owner = environment.get("TYPEQL_SNOWFLAKE_OWNER").map(PathBuf::from);
        if snowflake_owner
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            return Err(ApiError::new(
                500,
                "TYPEQL_SNOWFLAKE_OWNER requires an absolute path",
            ));
        }
        let env = self::environment(&root, environment)?;
        let get = |name: &str| env.get(name).map(|v| v.0.clone()).unwrap_or_default();
        let port = get("PORT");
        let port = if port.is_empty() {
            4310
        } else {
            let number = port
                .trim()
                .parse::<f64>()
                .map_err(|_| ApiError::new(500, "Некорректный PORT"))?;
            if !number.is_finite() || number.fract() != 0.0 || !(1.0..=65535.0).contains(&number) {
                return Err(ApiError::new(500, "Некорректный PORT"));
            }
            number as u16
        };
        if port == 0 {
            return Err(ApiError::new(500, "Некорректный PORT"));
        }
        let account = get("SNOWFLAKE_ACCOUNT").trim().to_owned();
        if !account.is_empty()
            && !super::matches(r"^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$", &account)
        {
            return Err(ApiError::new(
                500,
                "Некорректный SNOWFLAKE_ACCOUNT: ожидается идентификатор аккаунта без URL",
            ));
        }
        let execution = ExecutionLimits::resolve(project.as_deref(), &env)?;
        let previews = get("TYPEQL_PREVIEW_DIR");
        let read_scope = env
            .get("TYPEQL_READ_SCOPE")
            .map(|(scope, _)| {
                serde_json::from_str(scope)
                    .map_err(|_| ApiError::new(500, "Invalid TYPEQL_READ_SCOPE"))
            })
            .transpose()?;
        let read_sqlite = env
            .get("TYPEQL_READ_SQLITE")
            .map(|(path, _)| PathBuf::from(path));
        let read_raw_sqlite = env
            .get("TYPEQL_READ_RAW_SQLITE")
            .map(|(path, _)| PathBuf::from(path));
        if read_raw_sqlite
            .as_ref()
            .is_some_and(|path| !path.is_absolute() || read_sqlite.is_none())
        {
            return Err(ApiError::new(
                500,
                "TYPEQL_READ_RAW_SQLITE requires an absolute path and TYPEQL_READ_SQLITE",
            ));
        }
        if read_sqlite
            .as_ref()
            .is_some_and(|path| !path.is_absolute() || read_scope.is_none())
        {
            return Err(ApiError::new(
                500,
                "TYPEQL_READ_SQLITE requires an absolute path and TYPEQL_READ_SCOPE",
            ));
        }
        Ok(Self {
            read_scope,
            snowflake_owner,
            read_sqlite,
            read_raw_sqlite,
            preview_dir: resolve(
                &root,
                if previews.is_empty() {
                    ".typeql/previews"
                } else {
                    &previews
                },
            ),
            static_dir: library.join("web/dist/explorer/browser"),
            library,
            root,
            port,
            snowflake: SnowflakeConfig {
                account,
                user: get("SNOWFLAKE_USER"),
                database: get("SNOWFLAKE_DATABASE"),
                schema: get("SNOWFLAKE_SCHEMA"),
                warehouse: get("SNOWFLAKE_WAREHOUSE"),
                role: get("SNOWFLAKE_ROLE"),
                private_key: get("SNOWFLAKE_PRIVATE_KEY"),
                passphrase: get("SNOWFLAKE_PRIVATE_KEY_PASSPHRASE"),
            },
            execution,
        })
    }
    pub fn identity(&self) -> String {
        hash(serde_json::to_string(&[&self.root]).unwrap().as_bytes())
    }
}
// Node parseEnv semantics: no shell expansion; quoted values may span lines.
fn parse_env(source: &str) -> Result<HashMap<String, String>, String> {
    let mut result = HashMap::new();
    let mut lines = source.lines().enumerate();
    while let Some((number, line)) = lines.next() {
        let line = line.trim().strip_prefix("export ").unwrap_or(line.trim());
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !super::matches(r"^[A-Za-z_][A-Za-z0-9_]*$", key) {
            continue;
        }
        let value = value.trim_start();
        let value = if let Some(quote) = value
            .chars()
            .next()
            .filter(|c| ['\'', '"', '`'].contains(c))
        {
            let mut rest = value[1..].to_owned();
            loop {
                if let Some(end) = rest.find(quote) {
                    rest.truncate(end);
                    break;
                }
                match lines.next() {
                    Some((_, next)) => {
                        rest.push('\n');
                        rest.push_str(next);
                    }
                    None => {
                        return Err(format!(
                            "незакрытая кавычка {quote} в значении {key} (строка {})",
                            number + 1
                        ))
                    }
                }
            }
            rest
        } else {
            value.split('#').next().unwrap_or("").trim().to_owned()
        };
        result.insert(key.to_owned(), value);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_paths_follow_the_resolved_project_and_assets_follow_the_library() {
        let sdk = std::env::temp_dir().join(format!("typeql-settings-{}", uuid::Uuid::new_v4()));
        let project = sdk.join("example");
        fs::create_dir_all(&project).unwrap();
        fs::write(sdk.join("typeql.json"), r#"{"project":"example"}"#).unwrap();
        fs::write(project.join("typeql.json"), r#"{"library":".."}"#).unwrap();
        let sdk = sdk.canonicalize().unwrap();
        let project = project.canonicalize().unwrap();
        fs::write(
            project.join(".env"),
            "TYPEQL_SNOWFLAKE_OWNER=untrusted.json",
        )
        .unwrap();
        let settings = Settings::with_environment(&sdk, HashMap::new()).unwrap();
        assert!(settings.snowflake_owner.is_none());
        assert_eq!(settings.root, project);
        assert_eq!(settings.library, sdk.canonicalize().unwrap());
        assert_eq!(settings.preview_dir, project.join(".typeql/previews"));
        assert_eq!(settings.static_dir, sdk.join("web/dist/explorer/browser"));
        let settings = Settings::with_environment(
            &sdk,
            HashMap::from([("TYPEQL_PREVIEW_DIR".into(), "scratch/previews".into())]),
        )
        .unwrap();
        assert_eq!(settings.preview_dir, project.join("scratch/previews"));
        assert!(!sdk.join(".typeql").exists());
        fs::remove_dir_all(sdk).unwrap();
    }

    #[test]
    fn port_accepts_existing_integer_number_formats() {
        for value in ["4310", " 4310 ", "4310.0", "4.31e3"] {
            let settings = Settings::with_environment(
                Path::new("/tmp/typeql-settings"),
                HashMap::from([("PORT".into(), value.into())]),
            )
            .unwrap();
            assert_eq!(settings.port, 4310);
        }
        for value in ["0", "65536", "4310.5", "NaN", "inf"] {
            assert!(Settings::with_environment(
                Path::new("/tmp/typeql-settings"),
                HashMap::from([("PORT".into(), value.into())])
            )
            .is_err());
        }
    }
    #[test]
    fn dotenv_preserves_secrets_without_expansion() {
        let env = parse_env(
            "export A=one # comment\nK=\"line1\nline2\"\nP='op://vault/item/field'\nX=$A\n",
        )
        .unwrap();
        assert_eq!(env["A"], "one");
        assert_eq!(env["K"], "line1\nline2");
        assert_eq!(env["X"], "$A");
    }
}
