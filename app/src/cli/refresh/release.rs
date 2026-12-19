//! Read-only barrier. The consumer must keep this build and database closed
//! and immutable through the atomic switch. A report never authorizes a
//! different snapshot and cannot reserve a mutable path.
use super::{
    read_scope, refresh_runner, value, ModelBuilder, Path, Result, Workspace, REFRESH_USAGE,
};
use crate::{
    refresh::saved_release,
    saved::{SavedReply, SavedRequest},
};
use typeql_protocol::refresh::{fingerprint, Position, SchemaProfile};

struct Options<'a> {
    program: &'a Path,
    scope: &'a Path,
    expected: Option<&'a str>,
    dialect: SchemaProfile,
}

fn parse(args: &[String]) -> Result<Options<'_>> {
    let mut profile = None;
    let (mut program, mut scope, mut expected) = (None, None, None);
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        match flag {
            "--dialect" if profile.is_none() => profile = Some(value(&mut args, flag)?),
            "--run" if program.is_none() => program = Some(Path::new(value(&mut args, flag)?)),
            "--scope" if scope.is_none() => scope = Some(Path::new(value(&mut args, flag)?)),
            "--expect" if expected.is_none() => {
                let id = value(&mut args, flag)?;
                if !super::valid_fingerprint(id) {
                    return Err("refresh: --expect requires a release ID".into());
                }
                expected = Some(id);
            }
            _ => return Err(REFRESH_USAGE.into()),
        }
    }
    Ok(Options {
        program: program.ok_or(REFRESH_USAGE)?,
        scope: scope.ok_or(REFRESH_USAGE)?,
        expected,
        dialect: super::dialect(profile)?,
    })
}

/// Offline inventory only. History witnesses may still depend on the
/// supplier's pinned registry, so this cannot issue a release ID.
pub(super) fn preflight(workspace: Workspace, args: &[String]) -> Result<i32> {
    let (mut file, mut profile) = (None, None);
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        match flag {
            "--scope" if file.is_none() => file = Some(Path::new(value(&mut args, flag)?)),
            "--dialect" if profile.is_none() => profile = Some(value(&mut args, flag)?),
            _ => return Err(REFRESH_USAGE.into()),
        }
    }
    let file = file.ok_or(REFRESH_USAGE)?;
    let scope = read_scope(file)?;
    let dialect = super::dialect(profile)?.as_str();
    let model = ModelBuilder::shared(workspace)?;
    let request = saved_release(&model, &scope, dialect, None)?;
    let SavedReply::StatisticsManifest(manifest) = model.execute_saved(
        SavedRequest::StatisticsManifest {
            scope: scope.clone(),
            slice: None,
            registries: vec![],
        },
        || false,
    )?
    else {
        return Err("unexpected statistics manifest response".into());
    };
    if saved_release(&model, &scope, dialect, None)? != request || read_scope(file)? != scope {
        return Err("stale: saved build or scope changed during preflight".into());
    }
    let missing: Vec<_> = manifest
        .checks
        .iter()
        .filter(|check| {
            matches!(
                check.evidence,
                typeql_core::statistics::Evidence::NoEvidence { .. }
            )
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({
            "request": request, "checks": manifest.checks.len(), "jobs": manifest.jobs.len(),
            "no_evidence": missing,
        })
    );
    Ok(0)
}

#[derive(serde::Serialize)]
struct Head {
    target: String,
    publication: Position,
    plan_id: String,
}

pub(super) fn run(workspace: Workspace, args: &[String]) -> Result<i32> {
    let Options {
        program,
        scope: file,
        expected,
        dialect,
    } = parse(args)?;
    let dialect = dialect.as_str();
    let scope = read_scope(file)?;
    let model = ModelBuilder::shared(workspace)?;
    let request = saved_release(&model, &scope, dialect, None)?;
    let snapshot = refresh_runner::inspect_release(program, &request)?;
    let release_id = fingerprint(&snapshot);
    let heads = snapshot
        .heads
        .iter()
        .map(|head| Head {
            target: head.definition.target.clone(),
            publication: head.publication.clone(),
            plan_id: head.plan_id.clone(),
        })
        .collect::<Vec<_>>();
    if saved_release(&model, &scope, dialect, Some(snapshot))? != request
        || read_scope(file)? != scope
    {
        return Err("stale: saved build or scope changed during verification".into());
    }
    if expected.is_some_and(|id| id != release_id) {
        return Err("stale: release ID changed, keep the deployment closed".into());
    }
    println!(
        "{}",
        serde_json::json!({
            "release_id": release_id,
            "build": request.build,
            "compiler": request.compiler,
            "scope": scope,
            "dialect": dialect,
            "heads": heads,
        })
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_uses_one_explicit_profile_or_defaults_to_sqlite() {
        let mut args = ["--run", "adapter", "--scope", "scope"]
            .map(String::from)
            .to_vec();
        assert_eq!(parse(&args).unwrap().dialect, SchemaProfile::Sqlite);
        args.push("--dialect".into());
        assert!(parse(&args).is_err());
        args.push("unknown".into());
        assert!(parse(&args).is_err());
        *args.last_mut().unwrap() = "snowflake".into();
        assert_eq!(parse(&args).unwrap().dialect, SchemaProfile::Snowflake);
        args.extend(["--dialect", "sqlite"].map(String::from));
        assert!(parse(&args).is_err());
    }
}
