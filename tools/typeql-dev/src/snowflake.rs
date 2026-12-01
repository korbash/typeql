//! Execute independent catalog models through the normal Explorer endpoints.
use crate::{sdk_store::check_revision, Result};
use chrono::DateTime;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

#[path = "../../../spec/snowflake_conformance/numeric_text.rs"]
mod numeric_text;

struct Project {
    root: PathBuf,
    launcher: PathBuf,
}

impl Project {
    fn command(&self) -> Command {
        self.command_for(&self.launcher)
    }

    fn command_for(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(&self.root)
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_PROJECT_MODULE")
            .env_remove("TYPEQL_LIBRARY_ROOT")
            .env_remove("TYPEQL_STORE_FILE");
        command
    }

    fn check(&self) -> Result<()> {
        let output = self.command().arg("check").output()?;
        if output.status.success() {
            return Ok(());
        }
        if let Ok(report) = serde_json::from_slice::<Value>(&output.stdout) {
            return Err(format!("check failed ({}): {}", output.status, report["errors"]).into());
        }
        Err(format!(
            "check failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        match self.command().args(["owner", "stop"]).output() {
            Ok(output) if output.status.success() => {
                if let Err(error) = fs::remove_dir_all(&self.root) {
                    eprintln!("could not remove {}: {error}", self.root.display());
                }
            }
            _ => eprintln!("Snowflake test project retained at {}", self.root.display()),
        }
    }
}

struct Explorer {
    origin: String,
    token: String,
}

impl Explorer {
    fn start(project: &Project) -> Result<Self> {
        let output = project.command().arg("--web-start").output()?;
        if !output.status.success() {
            return Err(format!(
                "could not start the conformance Explorer ({})",
                output.status
            )
            .into());
        }
        let address: Value = serde_json::from_slice(&output.stdout)?;
        let origin = address["origin"]
            .as_str()
            .filter(|origin| {
                origin.starts_with("http://127.0.0.1:") || origin.starts_with("http://localhost:")
            })
            .ok_or("conformance Explorer did not return a loopback origin")?;
        let token = address["access_token"]
            .as_str()
            .ok_or("missing Explorer access token")?;
        Ok(Self {
            origin: origin.into(),
            token: token.into(),
        })
    }

    fn request(&self, action: &str, request: &Value) -> Result<Value> {
        // Keep the access token and JSON payload out of the process arguments.
        let mut process = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--max-time",
                "600",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = process
            .stdin
            .take()
            .ok_or("curl does not have an input pipe")?;
        writeln!(input, "url = \"{}/api/{action}\"", self.origin)?;
        writeln!(input, "header = \"x-typeql-token: {}\"", self.token)?;
        writeln!(input, "header = \"content-type: application/json\"")?;
        writeln!(
            input,
            "data-binary = {}",
            serde_json::to_string(&request.to_string())?
        )?;
        drop(input);
        let output = process.wait_with_output()?;
        if !output.status.success() {
            return Err(format!("Explorer {action} failed ({})", output.status).into());
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    fn query(&self, parameters: &Value) -> Result<Value> {
        let selector = json!({"path": "project.lua"});
        let preview = self.request("compile", &json!({"selector": selector}))?;
        let generation = preview["generation"]
            .as_str()
            .ok_or_else(|| format!("compile did not produce a generation: {}", preview["error"]))?;
        if !preview["sql"].is_string() {
            return Err(format!("compile did not produce SQL: {}", preview["error"]).into());
        }
        let response = self.request(
            "execute",
            &json!({
                "selector": selector, "generation": generation, "parameters": parameters, "arguments": {},
            }),
        )?;
        if !response["rows"].is_array() || response["truncated"] == true {
            return Err(format!("invalid result: {}", response["error"]).into());
        }
        Ok(response)
    }

    fn native_timestamp(&self, project: &Project) -> Result<Value> {
        let preview = self.request("compile", &json!({"selector": {"path": "project.lua"}}))?;
        if !preview["sql"].is_string() {
            return Err(format!("compile failed: {}", preview["error"]).into());
        }
        let checker = project
            .launcher
            .with_file_name(format!("typeql-check{}", env::consts::EXE_SUFFIX));
        let mut command = project.command_for(&checker);
        command
            .arg("--snowflake-native-timestamp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = command.spawn()?;
        let mut input = child.stdin.take().ok_or("missing fixture stdin")?;
        serde_json::to_writer(&mut input, &preview)?;
        drop(input);
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(format!("native timestamp fixture failed ({})", output.status).into());
        }
        let response: Value = serde_json::from_slice(&output.stdout)?;
        if response["truncated"] == true {
            return Err("native timestamp fixture returned more than one row".into());
        }
        Ok(response)
    }
}

fn decimal(value: &Value) -> Option<String> {
    let display;
    let text = if let Some(text) = value.as_str() {
        text
    } else if value.is_number() {
        display = value.to_string();
        &display
    } else {
        return None;
    };
    let (negative, coefficient, scale) = numeric_text::decimal_parts(text)?;
    let sign = if negative { "-" } else { "" };
    Some(format!("{sign}{coefficient}e{scale}"))
}

fn rows(rows: &Value, columns: &[Value]) -> Result<BTreeMap<String, usize>> {
    let mut counts = BTreeMap::new();
    for row in rows.as_array().ok_or("expected an array of rows")? {
        let row = row
            .as_array()
            .filter(|row| row.len() == columns.len())
            .ok_or("row has the wrong width")?;
        let row = row
            .iter()
            .zip(columns)
            .map(|(value, column)| {
                let canonical = match column["type"].as_str() {
                    Some("type/Integer" | "type/Decimal" | "type/Float") => decimal(value),
                    Some("type/DateTime") => value
                        .as_str()
                        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                        .map(|datetime| datetime.to_utc().to_rfc3339()),
                    _ => None,
                };
                canonical.map_or_else(|| value.clone(), Value::String)
            })
            .collect::<Vec<_>>();
        *counts.entry(serde_json::to_string(&row)?).or_insert(0) += 1;
    }
    Ok(counts)
}

// Only explicitly declared numeric-text outputs admit decimal/exponent variants.
// Ordinary text, booleans and exact typed numeric columns retain their contracts.
fn native_numeric_text_rows(input: &Value, columns: &[Value], contract: &Value) -> Value {
    let mut result = input.clone();
    let names = columns
        .iter()
        .map(|column| column["name"].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>();
    if let Some(rows) = result.as_array_mut() {
        for row in rows {
            numeric_text::normalize_row(row, &names, contract);
        }
    }
    result
}

pub(super) fn run(sdk: &Path, args: &[String]) -> Result<()> {
    let launcher = sdk.join(format!("bin/typeql{}", env::consts::EXE_SUFFIX));
    let embedded = launcher
        .is_file()
        .then(|| Command::new(&launcher).arg("--sdk-revision").output())
        .transpose()?;
    let embedded = embedded
        .as_ref()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout))
        .unwrap_or_default();
    let embedded = embedded.trim();
    let (revision, selected) = match args.split_first() {
        Some((revision, selected)) if check_revision(revision).is_ok() => (revision.as_str(), selected),
        _ if !embedded.is_empty() => (embedded, args),
        _ => return Err("usage: snowflake REVISION [CASE ...] (full lowercase commit ID required for development builds)".into()),
    };
    check_revision(revision)?;
    if !embedded.is_empty() && embedded != revision {
        return Err(format!(
            "Snowflake revision {revision} does not match SDK revision {embedded}"
        )
        .into());
    }
    let directory = sdk.join("target/snowflake-conformance");
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{revision}.log"));
    let mut journal = fs::File::options().create(true).append(true).open(&path)?;
    println!("Snowflake journal: {}", path.display());
    writeln!(
        journal,
        "\nrevision={revision} started={} selected={selected:?}",
        DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).to_rfc3339()
    )?;
    let result = run_cases(sdk, selected, &mut journal);
    match &result {
        Ok(()) => writeln!(journal, "result=PASS")?,
        Err(error) => writeln!(journal, "result=FAIL {error}")?,
    }
    result
}

fn run_cases(sdk: &Path, selected: &[String], journal: &mut impl Write) -> Result<()> {
    if [
        "SNOWFLAKE_ACCOUNT",
        "SNOWFLAKE_USER",
        "SNOWFLAKE_DATABASE",
        "SNOWFLAKE_PRIVATE_KEY",
    ]
    .into_iter()
    .any(|name| env::var_os(name).is_none_or(|value| value.is_empty()))
    {
        return Err("Snowflake conformance requires SNOWFLAKE_ACCOUNT, SNOWFLAKE_USER, SNOWFLAKE_DATABASE and SNOWFLAKE_PRIVATE_KEY in the environment".into());
    }
    let suite = sdk.join("spec/snowflake_conformance");
    let manifest: Value = serde_json::from_slice(&fs::read(suite.join("cases.json"))?)?;
    let cases = manifest
        .as_object()
        .ok_or("conformance cases must be a JSON object")?;
    for name in selected {
        if !cases.contains_key(name) {
            return Err(format!("no Snowflake conformance case {name}").into());
        }
    }
    let launcher = sdk.join(format!("bin/typeql{}", env::consts::EXE_SUFFIX));
    if !launcher.is_file() {
        return Err("build the SDK before running Snowflake conformance".into());
    }
    let root = sdk
        .join("target")
        .join(format!("snowflake-conformance-{}", std::process::id()));
    fs::create_dir_all(root.parent().unwrap())?;
    fs::create_dir(&root)?;
    let project = Project { root, launcher };
    fs::write(
        project.root.join("typeql.json"),
        json!({"library": sdk, "entrypoint": "project"}).to_string(),
    )?;
    fs::copy(suite.join("support.lua"), project.root.join("support.lua"))?;
    fs::copy(
        suite.join("probe_rows.lua"),
        project.root.join("probe_rows.lua"),
    )?;
    // Install the initial entrypoint before Explorer starts. Every subsequent
    // request sees a saved replacement of this independent model.
    fs::write(project.root.join("project.lua"), "return true\n")?;
    let explorer = Explorer::start(&project)?;
    let mut failures = Vec::new();
    let mut passed = 0;
    for (name, expected) in cases {
        if !selected.is_empty() && !selected.contains(name) {
            continue;
        }
        let model = expected["model"].as_str().unwrap_or(name);
        let source = fs::read(suite.join("models").join(format!("{model}.lua")))?;
        fs::write(project.root.join("pending.tmp"), source)?;
        fs::rename(
            project.root.join("pending.tmp"),
            project.root.join("project.lua"),
        )?;
        let empty = json!({});
        let parameters = expected.get("parameters").unwrap_or(&empty);
        let result = project
            .check()
            .and_then(|()| {
                if expected["native_timestamp"] == true {
                    explorer.native_timestamp(&project)
                } else {
                    explorer.query(parameters)
                }
            })
            .and_then(|result| {
                let actual = result["columns"]
                    .as_array()
                    .ok_or("missing output columns")?;
                let columns: Vec<_> = actual.iter().map(|column| column["name"].clone()).collect();
                let expected_columns = expected["columns"]
                    .as_array()
                    .ok_or("expected an array of output column names")?;
                let mut expected_rows = expected["rows"].clone();
                let columns_match = if expected["match_columns_by_name"] == true {
                    let reorder: Option<Vec<_>> = columns
                        .iter()
                        .map(|name| {
                            expected_columns
                                .iter()
                                .position(|expected| expected == name)
                        })
                        .collect();
                    if let Some(reorder) = reorder.filter(|positions| {
                        positions.len() == expected_columns.len()
                            && positions
                                .iter()
                                .copied()
                                .collect::<std::collections::BTreeSet<_>>()
                                .len()
                                == expected_columns.len()
                    }) {
                        for row in expected_rows
                            .as_array_mut()
                            .ok_or("expected an array of rows")?
                        {
                            let old = row
                                .as_array()
                                .filter(|row| row.len() == reorder.len())
                                .ok_or("expected row has the wrong width")?;
                            *row = Value::Array(
                                reorder.iter().map(|&index| old[index].clone()).collect(),
                            );
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    &columns == expected_columns
                };
                if !columns_match
                    || rows(
                        &native_numeric_text_rows(&result["rows"], actual, expected),
                        actual,
                    )? != rows(
                        &native_numeric_text_rows(&expected_rows, actual, expected),
                        actual,
                    )?
                {
                    return Err(format!(
                        "expected {expected}, got {}",
                        json!({"columns": columns, "rows": result["rows"]})
                    )
                    .into());
                }
                Ok(())
            });
        match result {
            Ok(()) => {
                passed += 1;
                println!("{name}: PASS");
                writeln!(journal, "{name}: PASS")?;
            }
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    println!(
        "Snowflake conformance: {passed} passed, {} failed",
        failures.len()
    );
    writeln!(
        journal,
        "Snowflake conformance: {passed} passed, {} failed",
        failures.len()
    )?;
    if !failures.is_empty() {
        return Err(failures.join("\n").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_text_contract_compares_values_only_on_declared_columns() {
        let columns = [
            json!({"name":"native","type":"type/Text"}),
            json!({"name":"literal","type":"type/Text"}),
        ];
        let contract = json!({"native_numeric_text_columns":["native"]});
        let normalize = |v| native_numeric_text_rows(&v, &columns, &contract);
        assert_eq!(
            normalize(json!([["0.00000000000000000001", "text"]])),
            normalize(json!([["1e-20", "text"]]))
        );
        assert_ne!(
            normalize(json!([["0.5", "1e-20"]])),
            normalize(json!([["0.5", "0.00000000000000000001"]]))
        );
        assert_ne!(
            normalize(json!([["0.5", "text"]])),
            normalize(json!([["0.6", "text"]]))
        );
    }

    #[test]
    fn numeric_text_contract_keeps_numeric_looking_text_in_mixed_rows() {
        let columns = [json!({"name":"value"}), json!({"name":"kind"})];
        let contract = json!({
            "native_numeric_text_columns":["value"],
            "native_numeric_text_when":{"column":"kind","values":[1]}
        });
        let normalize = |rows| native_numeric_text_rows(&rows, &columns, &contract);
        assert_eq!(
            normalize(json!([["7.00", 1]])),
            normalize(json!([["7", 1]]))
        );
        assert_ne!(normalize(json!([["007", 2]])), normalize(json!([["7", 2]])));
    }

    #[test]
    fn rows_compare_instant_and_number_values_exactly() {
        let columns = [
            json!({"type": "type/DateTime"}),
            json!({"type": "type/Decimal"}),
        ];
        let counted = |row| rows(&row, &columns).unwrap();
        let expected = counted(json!([["2024-03-31T21:30:00Z", "0.30000000000000004"]]));
        assert_eq!(
            expected,
            counted(json!([[
                "2024-04-01T00:30:00.000000000+03:00",
                "3.0000000000000004e-1"
            ]]))
        );
        assert_ne!(
            expected,
            counted(json!([[
                "2024-03-31T21:30:00.000000001Z",
                "0.30000000000000004"
            ]]))
        );
        assert_ne!(expected, counted(json!([["2024-03-31T21:30:00Z", "0.3"]])));
    }

    #[test]
    fn rows_keep_text_and_boolean_types() {
        let columns = [
            json!({"type": "type/Text"}),
            json!({"type": "type/Boolean"}),
        ];
        let counted = |row| rows(&row, &columns).unwrap();
        let expected = counted(json!([["2024-03-31T21:30:00Z", true]]));
        assert_ne!(expected, counted(json!([["2024-03-31T21:30:00Z", 1]])));
        assert_ne!(
            expected,
            counted(json!([["2024-04-01T00:30:00+03:00", true]]))
        );
    }
}
