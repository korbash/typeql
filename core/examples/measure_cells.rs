//! Reproducible size and time of the saved cell graph.
//! Usage: measure_cells TYPEQL SDK SCENARIO MODULES [RUNS]
//!
//! `fields` is the historical fixture: 100 declared fields per module (20
//! modules are 2k declarations, 200 are 20k). `formulas` adds filters, sums,
//! CASE and paths over a relation with the same number of publications.
//! Every run starts with an empty store and measures a cold check, a check
//! by a new owner of the same store and a check after editing one module.
use redb::{ReadOnlyDatabase, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle};
use serde_json::{json, Value};
use std::{collections::HashMap, env, fs, path::{Path, PathBuf}, process::Command, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Project {
    root: PathBuf,
    typeql: PathBuf,
}

impl Project {
    fn command(&self) -> Command {
        let mut command = Command::new(&self.typeql);
        command
            .current_dir(&self.root)
            .env("TYPEQL_SELECTED_LAUNCHER", "measurement")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0");
        for name in ["TYPEQL_ROOT", "TYPEQL_STORE_FILE", "TYPEQL_STORE_INPUTS", "TYPEQL_STORE_INPUTS_FILE"] {
            command.env_remove(name);
        }
        command
    }

    /// Wall time, rebuild counters and the memory of the process that owns
    /// the graph after the answer.
    fn check(&self) -> Result<Value> {
        let started = Instant::now();
        let output = self.command().arg("check").output()?;
        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        if !output.status.success() {
            return Err(format!(
                "check failed: {}{}",
                String::from_utf8_lossy(&output.stdout).chars().take(2000).collect::<String>(),
                String::from_utf8_lossy(&output.stderr),
            )
            .into());
        }
        let report: Value = serde_json::from_slice(&output.stdout)?;
        let owner: Value = serde_json::from_slice(&fs::read(self.root.join(".typeql/workspace-owner.json"))?)?;
        Ok(json!({
            "wall_ms": wall_ms,
            "owner_pss_kib": owner["pid"].as_u64().and_then(pss),
            "attempt": report["attempt"],
        }))
    }

    fn stop(&self) -> Result<()> {
        let output = self.command().args(["owner", "stop"]).output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        Ok(())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = self.stop();
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn pss(pid: u64) -> Option<u64> {
    fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("Pss:")?.split_whitespace().next()?.parse().ok())
}

fn fields(module: usize, edited: bool) -> String {
    let mut source = format!(
        "\nlocal helper=tq.String\nlocal ns=tq.namespace('m{module}');ns.Model=tq.dimension{{key=tq.Integer}};tq.use(ns)\n"
    );
    for field in 0..100 {
        let kind = match field {
            0 | 1 => "helper",
            99 if edited => "tq.Bool",
            _ => "tq.String",
        };
        source += &format!("ns.Model:with_namespace(ns):declare('field{field}',{kind})\n");
    }
    source + "return true\n"
}

fn formulas(module: usize, edited: bool) -> String {
    let mut source = format!(
        "\nlocal ns=tq.namespace('m{module}')\ntq.set_default_namespace(ns)\ntq.use(ns)\n\
         ns.User=tq.dimension{{key=tq.Integer}}\nns.Deal=tq.dimension{{key=tq.Integer}}\n\
         local User,Deal=ns.User,ns.Deal\nUser:declare('country',tq.String)\n\
         ns.German=User:filter(User.country:eq('DE'))\n\
         Deal:declare('buyer',User)\nDeal:declare('partner',ns.German|nil)\nDeal:declare('amount',tq.Number)\n"
    );
    for step in 0..20 {
        let bound = if edited && step == 19 { 1000 } else { step * 10 };
        source += &format!(
            "ns.Large{step}=Deal:filter(Deal.amount:gt({bound}))\n\
             User.sum{step}=ns.Large{step}.amount:sum{{by=ns.Large{step}.buyer}}\n\
             Deal.tier{step}=Deal:case{{{{Deal.amount:gt({bound}),Deal.amount+{step}}}}}\n\
             Deal.partner{step}=Deal.partner\n\
             Deal.country{step}=Deal.partner{step}.country\n"
        );
    }
    source + "return true\n"
}

/// Length of the type block, the first element of the pair after the depth
/// and the hash. The rest of the row is the value.
fn signature_bytes(row: &[u8]) -> Option<usize> {
    use serde::Deserialize;
    let pair = row.get(4 + 32 + 1..)?;
    let mut rest = pair;
    serde::de::IgnoredAny::deserialize(&mut rmp_serde::Deserializer::new(&mut rest)).ok()?;
    Some(pair.len() - rest.len())
}

/// Payload bytes by table. `blocks` counts equal result rows and shows how
/// much a shared block table could save.
fn tables(path: &Path) -> Result<Value> {
    let database = ReadOnlyDatabase::open(path)?;
    let read = database.begin_read()?;
    let mut sizes = serde_json::Map::new();
    for handle in read.list_tables()? {
        let name = handle.name().to_owned();
        let table = read.open_untyped_table(handle)?;
        let stats = table.stats()?;
        sizes.insert(name, json!({
            "rows": table.len()?,
            "payload_bytes": stats.stored_bytes(),
            "metadata_bytes": stats.metadata_bytes(),
            "fragmented_bytes": stats.fragmented_bytes(),
        }));
    }
    let results = read.open_table(TableDefinition::<&[u8; 32], &[u8]>::new("cells.results"))?;
    let mut lengths = Vec::new();
    let mut signatures = 0;
    let mut distinct = HashMap::<Vec<u8>, usize>::new();
    for row in results.iter()? {
        let (_, value) = row?;
        lengths.push(value.value().len());
        signatures += signature_bytes(value.value()).unwrap_or(0);
        *distinct.entry(value.value().to_vec()).or_default() += 1;
    }
    lengths.sort_unstable();
    let at = |part: usize| lengths.get((lengths.len().max(1) - 1) * part / 100).copied();
    Ok(json!({
        "file_bytes": fs::metadata(path)?.len(),
        "tables": sizes,
        "result_row_bytes": {"p50": at(50), "p90": at(90), "p99": at(99), "max": at(100)},
        "signature_bytes": signatures,
        "distinct_result_rows": distinct.len(),
    }))
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [typeql, sdk, scenario, modules, rest @ ..] = args.as_slice() else {
        return Err("usage: measure_cells TYPEQL SDK fields|formulas MODULES [RUNS]".into());
    };
    let build: fn(usize, bool) -> String = match scenario.as_str() {
        "fields" => fields,
        "formulas" => formulas,
        other => return Err(format!("unknown scenario {other}").into()),
    };
    let modules: usize = modules.parse()?;
    let runs: usize = rest.first().map(|n| n.parse()).transpose()?.unwrap_or(1);
    if modules == 0 || runs == 0 {
        return Err("MODULES and RUNS must be positive".into());
    }
    let (typeql, sdk) = (fs::canonicalize(typeql)?, fs::canonicalize(sdk)?);
    for run in 0..runs {
        let root = env::temp_dir().join(format!("typeql-measure-{}-{run}", std::process::id()));
        fs::create_dir_all(root.join("model"))?;
        let project = Project { root: root.clone(), typeql: typeql.clone() };
        fs::write(root.join("typeql.json"), json!({"library": sdk}).to_string())?;
        for module in 0..modules {
            fs::write(root.join(format!("model/m{module}.lua")), build(module, false))?;
        }
        let cold = project.check()?;
        project.stop()?;
        let store = root.join(".typeql/model.redb");
        let saved = tables(&store)?;
        let reopened = project.check()?;
        let last = modules - 1;
        fs::write(root.join(format!("model/m{last}.lua")), build(last, true))?;
        let edited = project.check()?;
        println!("{}", json!({
            "scenario": scenario, "modules": modules, "run": run,
            "cold": cold, "reopened": reopened, "edited": edited, "store": saved,
        }));
    }
    Ok(())
}
