//! Plan against the saved model, discover through the consumer, then bind
//! against the current saved model. A preview is never an execution input.
use super::{statistics::value, Result};
use crate::{
    model_builder::ModelBuilder,
    refresh::{prepare, saved_plan},
    refresh_runner,
    workspace::Workspace,
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use typeql_protocol::refresh::{
    AccessScope, RefreshPlan, RefreshReceipt, RefreshRequest, SchemaProfile,
};

mod release;

pub const REFRESH_USAGE: &str = "usage: typeql refresh NAMESPACE.NAME [--dialect sqlite|snowflake] [--full|--reset] (--plan [--run EXEC --scope FILE] | --run EXEC --scope FILE)\n\
    usage: typeql refresh NAMESPACE.NAME --with NAMESPACE.NAME [--with ...] [--dialect sqlite] [--plan] --run EXEC --scope FILE\n\
    usage: typeql refresh NAMESPACE.NAME --recover PLAN_ID [--dialect sqlite|snowflake] --run EXEC --scope FILE\n\
     usage: typeql refresh --verify-release [--expect ID] [--dialect sqlite|snowflake] --run EXEC --scope FILE\n\
     usage: typeql refresh --preflight [--dialect sqlite|snowflake] --scope FILE";

#[derive(Debug)]
struct Options<'a> {
    target: &'a str,
    with: Vec<&'a str>,
    dialect: SchemaProfile,
    preview: bool,
    full: bool,
    reset: bool,
    recover: Option<&'a str>,
    adapter: Option<(&'a Path, &'a Path)>,
}

fn valid_fingerprint(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn dialect(name: Option<&str>) -> Result<SchemaProfile> {
    // Refresh predates profile selection and defaults to SQLite.
    name.map(SchemaProfile::try_from)
        .transpose()
        .map(|profile| profile.unwrap_or(SchemaProfile::Sqlite))
        .map_err(|_| "--dialect requires sqlite or snowflake".into())
}

fn qualified(s: &str) -> bool {
    !s.starts_with('-')
        && s.rsplit_once('.')
            .is_some_and(|(ns, name)| !ns.trim().is_empty() && !name.trim().is_empty())
}

fn parse(args: &[String]) -> Result<Options<'_>> {
    let mut args = args.iter().map(String::as_str);
    let target = args.next().filter(|s| qualified(s)).ok_or(REFRESH_USAGE)?;
    let mut with = Vec::new();
    let (mut preview, mut full, mut reset) = (false, false, false);
    let mut recover = None;
    let mut profile = None;
    let (mut program, mut scope) = (None, None);
    while let Some(flag) = args.next() {
        match flag {
            "--with" => {
                let other = value(&mut args, flag)?;
                if !qualified(other) || other == target || with.contains(&other) {
                    return Err(REFRESH_USAGE.into());
                }
                with.push(other);
            }
            "--dialect" if profile.is_none() => profile = Some(value(&mut args, flag)?),
            "--plan" if !preview => preview = true,
            "--full" if !full && !reset => full = true,
            "--reset" if !reset && !full => reset = true,
            "--recover" if recover.is_none() => {
                let id = value(&mut args, flag)?;
                if !valid_fingerprint(id) {
                    return Err("--recover requires a complete refresh plan ID".into());
                }
                recover = Some(id);
            }
            "--run" if program.is_none() => program = Some(Path::new(value(&mut args, flag)?)),
            "--scope" if scope.is_none() => scope = Some(Path::new(value(&mut args, flag)?)),
            _ => return Err(REFRESH_USAGE.into()),
        }
    }
    if recover.is_some() && (preview || full || reset) {
        return Err(REFRESH_USAGE.into());
    }
    let adapter = match (program, scope) {
        (None, None) if preview => None,
        (Some(program), Some(scope)) => Some((program, scope)),
        _ => return Err(REFRESH_USAGE.into()),
    };
    let dialect = dialect(profile)?;
    if !with.is_empty()
        && (dialect != SchemaProfile::Sqlite
            || adapter.is_none()
            || recover.is_some()
            || full
            || reset)
    {
        return Err(REFRESH_USAGE.into());
    }
    Ok(Options {
        target,
        with,
        dialect,
        preview,
        full,
        reset,
        recover,
        adapter,
    })
}

fn read_scope(file: &Path) -> Result<AccessScope> {
    let bytes = fs::read(file).map_err(|error| format!("cannot read --scope: {error}"))?;
    let invalid = "--scope requires JSON with nonempty connection, role and policy identifiers";
    let scope: AccessScope = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    if [&scope.connection, &scope.role, &scope.policy]
        .iter()
        .any(|value| value.trim().is_empty())
    {
        return Err(invalid.into());
    }
    Ok(scope)
}

pub(crate) fn prepare_plan(
    model: &ModelBuilder,
    request: RefreshRequest,
    program: Option<&Path>,
    elapsed: &mut Duration,
) -> Result<RefreshPlan> {
    prepare(
        request,
        program.map(|p| move |plan: &RefreshPlan| refresh_runner::discover(p, plan)),
        |request, base_only| {
            let start = Instant::now();
            let result = saved_plan(model, request, base_only);
            *elapsed += start.elapsed();
            result
        },
    )
}

#[derive(serde::Serialize)]
struct Report {
    plan: RefreshPlan,
    receipt: Option<RefreshReceipt>,
    planning_us: u128,
}

pub(super) fn run(workspace: Workspace, args: &[String]) -> Result<i32> {
    if args.first().is_some_and(|s| s == "--preflight") {
        return release::preflight(workspace, &args[1..]);
    }
    if args.first().is_some_and(|s| s == "--verify-release") {
        return release::run(workspace, &args[1..]);
    }
    let options = parse(args)?;
    let request = RefreshRequest {
        target: options.target.to_owned(),
        full: options.full,
        reset: options.reset,
        dialect: options.dialect.as_str().into(),
        scope: options
            .adapter
            .map(|(_, file)| read_scope(file))
            .transpose()?,
        discovery: None,
    };
    let mut elapsed = Duration::ZERO;
    let program = options.adapter.map(|(program, _)| program);
    if !options.with.is_empty() {
        let model = ModelBuilder::shared(workspace)?;
        let scope = request.scope.as_ref().ok_or(REFRESH_USAGE)?;
        let release = || crate::refresh::saved_release(&model, scope, "sqlite", None);
        let before = release()?;
        let mut plans = Vec::new();
        for target in std::iter::once(options.target).chain(options.with) {
            let member = RefreshRequest {
                target: target.into(),
                ..request.clone()
            };
            plans.push(prepare_plan(&model, member, program, &mut elapsed)?);
        }
        if release()? != before {
            return Err("refresh: model changed during joint planning, replan".into());
        }
        crate::refresh::bind_delivery(&mut plans)?;
        let receipts = if options.preview {
            None
        } else {
            Some(refresh_runner::execute_families(
                program.ok_or(REFRESH_USAGE)?,
                &plans,
            )?)
        };
        let report = serde_json::json!({"plans": plans, "receipts": receipts, "planning_us": elapsed.as_micros()});
        println!("{report}");
        return Ok(0);
    }
    let (plan, receipt) = if let Some(id) = options.recover {
        // Historical results belong to the original model and input cut.
        let (plan, receipt) = refresh_runner::recover(program.ok_or(REFRESH_USAGE)?, &request, id)?;
        (plan, Some(receipt))
    } else {
        let model = ModelBuilder::shared(workspace)?;
        let plan = prepare_plan(&model, request, program, &mut elapsed)?;
        let receipt = program
            .filter(|_| !options.preview && plan.action.executable())
            .map(|program| refresh_runner::execute(program, &plan))
            .transpose()?;
        (plan, receipt)
    };
    let success = options.preview || receipt.is_some();
    let report = Report {
        plan,
        receipt,
        planning_us: elapsed.as_micros(),
    };
    println!(
        "{}",
        serde_json::to_string(&report).map_err(|e| e.to_string())?
    );
    Ok(if success { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_requires_a_qualified_target_and_an_explicit_mode() {
        for input in [
            "",
            "--plan",
            "DEALS --plan",
            "raw. --plan",
            ".DEALS --plan",
            "raw.DEALS",
            "raw.DEALS --reset",
            "raw.DEALS --full --reset --plan",
            "raw.DEALS --plan --run adapter",
            "raw.DEALS --scope scope --plan",
            "raw.DEALS --run --scope scope",
            "raw.DEALS --run adapter --scope",
            "raw.DEALS --run adapter --scope s --scope s",
            "raw.DEALS --plan --plan",
            "raw.DEALS --plan --slice s",
            "raw.DEALS --plan --dialect",
            "raw.DEALS --plan --dialect unknown",
            "raw.DEALS --plan --dialect sqlite --dialect sqlite",
            "raw.DEALS --plan --run a --run b --scope s",
        ] {
            let args = input
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>();
            assert!(parse(&args).is_err(), "{input}");
        }
    }

    #[test]
    fn recovery_is_a_separate_read_only_operation() {
        let id = "a".repeat(64);
        let mut args = ["dwh.T", "--recover", &id].map(String::from).to_vec();
        assert!(parse(&args).is_err());
        args.extend(["--run", "a", "--scope", "s"].map(String::from));
        assert_eq!(parse(&args).unwrap().recover, Some(id.as_str()));
        for flag in ["--full", "--reset", "--plan", "--recover"] {
            let mut invalid = args.clone();
            invalid.push(flag.to_owned());
            if flag == "--recover" {
                invalid.push(id.clone());
            }
            assert!(parse(&invalid).is_err(), "{flag}");
        }
        for invalid in ["short".to_owned(), "x".repeat(64), "0".repeat(65)] {
            args[2] = invalid;
            assert!(parse(&args).is_err());
        }
    }

    #[test]
    fn joint_delivery_is_explicit_and_sqlite_only() {
        let args = ["d.A", "--with", "d.B", "--run", "a", "--scope", "s"].map(String::from);
        assert_eq!(parse(&args).unwrap().with, ["d.B"]);
        for flags in [
            "--with d.A",
            "--with d.B",
            "--with plain",
            "--with",
            "--dialect snowflake",
            "--full",
            "--reset",
        ] {
            let mut bad = args.to_vec();
            bad.extend(flags.split_whitespace().map(String::from));
            assert!(parse(&bad).is_err(), "{flags}");
        }
    }

    #[test]
    fn refresh_preserves_the_publication_and_the_write_boundary() {
        let args = ["a.dwh.TOTALS", "--plan", "--full"].map(String::from);
        let options = parse(&args).unwrap();
        assert_eq!(options.target, "a.dwh.TOTALS");
        assert_eq!(options.dialect, SchemaProfile::Sqlite);
        assert!(options.preview && options.full && options.adapter.is_none());
        let mut args = [
            "raw.DEALS",
            "--scope",
            "s",
            "--run",
            "a",
            "--reset",
            "--dialect",
            "snowflake",
        ]
        .map(String::from)
        .to_vec();
        let options = parse(&args).unwrap();
        assert!(!options.preview && options.reset);
        assert_eq!(options.dialect, SchemaProfile::Snowflake);
        assert_eq!(options.adapter, Some((Path::new("a"), Path::new("s"))));
        args.push("--plan".into());
        assert!(parse(&args).unwrap().preview);
    }
}
