//! Read-only barrier. The consumer must keep this build and database closed
//! and immutable through the atomic switch. A report never authorizes a
//! different snapshot and cannot reserve a mutable path.
use super::{
    read_scope, refresh_runner, value, AccessScope, ModelBuilder, Path, Result, SavedReply,
    SavedRequest, Workspace, REFRESH_USAGE,
};
use typeql_protocol::refresh::{fingerprint, Position, ReleaseRequest, ReleaseSnapshot};

fn parse(args: &[String]) -> Result<(&Path, &Path, Option<&str>)> {
    let (mut program, mut scope, mut expected) = (None, None, None);
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        match flag {
            "--run" if program.is_none() => program = Some(Path::new(value(&mut args, flag)?)),
            "--scope" if scope.is_none() => scope = Some(Path::new(value(&mut args, flag)?)),
            "--expect" if expected.is_none() => {
                let id = value(&mut args, flag)?;
                if id.len() != 64
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                {
                    return Err("refresh: --expect requires a release ID".into());
                }
                expected = Some(id);
            }
            _ => return Err(REFRESH_USAGE.into()),
        }
    }
    Ok((
        program.ok_or(REFRESH_USAGE)?,
        scope.ok_or(REFRESH_USAGE)?,
        expected,
    ))
}

fn saved(
    model: &ModelBuilder,
    scope: &AccessScope,
    snapshot: Option<ReleaseSnapshot>,
) -> Result<ReleaseRequest> {
    let operation = SavedRequest::RefreshRelease {
        scope: scope.clone(),
        snapshot: snapshot.map(Box::new),
    };
    let SavedReply::RefreshRelease(request) = model.execute_saved(operation, || false)? else {
        return Err("unexpected saved release response".into());
    };
    request.validate()?;
    if request.scope != *scope || request.compiler != typeql_core::ENGINE_HASH {
        return Err("refresh: release scope or compiler mismatch".into());
    }
    Ok(*request)
}

#[derive(serde::Serialize)]
struct Head {
    target: String,
    publication: Position,
    plan_id: String,
}

pub(super) fn run(workspace: Workspace, args: &[String]) -> Result<i32> {
    let (program, file, expected) = parse(args)?;
    let scope = read_scope(file)?;
    let model = ModelBuilder::shared(workspace)?;
    let request = saved(&model, &scope, None)?;
    let snapshot = refresh_runner::inspect_release(program, &request)?;
    let release_id = fingerprint(&snapshot);
    let heads = snapshot
        .heads
        .iter()
        .map(|head| Head {
            target: head.receipt.definition.target.clone(),
            publication: head.receipt.publication.clone(),
            plan_id: head.receipt.plan_id.clone(),
        })
        .collect::<Vec<_>>();
    if saved(&model, &scope, Some(snapshot))? != request || read_scope(file)? != scope {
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
            "heads": heads,
        })
    );
    Ok(0)
}
