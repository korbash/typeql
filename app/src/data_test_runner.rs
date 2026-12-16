//! Client-side protocol. One consumer process receives the batch on stdin and
//! returns a CompletedRun on stdout. Only the consumer opens a database.
//! A process failure aborts publication. SQL failures belong in job outcomes.
use std::{
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use typeql_core::statistics::{
    AcceptanceContext, AcceptanceReport, CompletedRun, Outcome, Rejection, StatisticsManifest,
};

/// Persist the original contract and answers in one rename. Planning against a
/// later revision must first establish completeness against this manifest.
/// Writers borrow the manifest to avoid copying SQL for the entire batch.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedRun<M = StatisticsManifest> {
    pub manifest: M,
    pub run: CompletedRun,
}

pub(crate) fn run(
    manifest: &StatisticsManifest,
    executable: &Path,
    output: &Path,
) -> Result<AcceptanceReport, String> {
    let completed = exchange(manifest, executable)?;
    publish(manifest, completed, output)
}

pub(crate) fn exchange<R: serde::de::DeserializeOwned>(
    manifest: &(impl serde::Serialize + Sync),
    executable: &Path,
) -> Result<R, String> {
    exchange_with(manifest, &mut Command::new(executable))
}

pub(crate) fn exchange_at(
    config: &crate::server::Config,
    db: &Path,
    manifest: &StatisticsManifest,
    executable: &Path,
) -> Result<CompletedRun, String> {
    let scope = serde_json::to_string(&manifest.scope).map_err(|e| e.to_string())?;
    let command = &mut Command::new(executable);
    config.configure_adapter(command);
    command
        .env("TYPEQL_REFRESH_SQLITE", db)
        .env("TYPEQL_REFRESH_SCOPE", scope)
        .env(
            "TYPEQL_DATA_TESTS_SLICE",
            manifest
                .slice
                .as_deref()
                .ok_or("missing verification slice")?,
        );
    exchange_with(manifest, command)
}

fn exchange_with<R: serde::de::DeserializeOwned>(
    manifest: &(impl serde::Serialize + Sync),
    command: &mut Command,
) -> Result<R, String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Neither the report nor CLI diagnostics may contain driver logs.
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start data-tests adapter: {e}"))?;
    let stdin = child.stdin.take().expect("piped stdin");
    // Drain stdout while sending the manifest, even on early adapter errors.
    let response = thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let mut input = BufWriter::new(stdin);
            serde_json::to_writer(&mut input, manifest).map_err(|_| "cannot send manifest")?;
            input.flush().map_err(|_| "cannot flush manifest")
        });
        let result = child
            .wait_with_output()
            .map_err(|_| "cannot read adapter output")?;
        if !result.status.success() {
            return Err(format!("data-tests adapter exited with {}", result.status));
        }
        writer.join().map_err(|_| "cannot send manifest")??;
        Ok(result.stdout)
    })?;
    // Do not echo malformed JSON, unknown fields, or raw database errors.
    serde_json::from_slice(&response).map_err(|_| "invalid data-tests adapter response".into())
}

pub(crate) fn redact(completed: &mut CompletedRun) {
    // Diagnostic text and examples stay in the consumer's own logs.
    for result in &mut completed.results {
        match &mut result.outcome {
            Outcome::Error { reason } => *reason = "adapter_error".into(),
            Outcome::NoEvidence { reason } => *reason = "adapter_no_evidence".into(),
            Outcome::Summary { .. } => {}
        }
    }
}

pub(crate) fn accept(
    manifest: &StatisticsManifest,
    completed: &mut CompletedRun,
) -> Result<AcceptanceReport, String> {
    redact(completed);
    let report = manifest.accept(
        completed,
        &AcceptanceContext {
            scope: manifest.scope.clone(),
            slice: manifest.slice.clone(),
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "invalid system clock")?
                .as_secs(),
            // This is the report for the just-completed measurement. Consumers
            // supply their own age limits on subsequent reads.
            max_age: Some(u64::MAX),
        },
    );
    if report.rejection.is_some() {
        return Err("adapter run does not match the manifest or is incomplete".into());
    }
    // Never persist malformed summaries (which can include arbitrary strings)
    // or attach an answer to another version of a job.
    if report.jobs.values().any(|rejection| {
        matches!(
            rejection,
            Rejection::Fingerprint
                | Rejection::Shape
                | Rejection::InvalidCount
                | Rejection::InconsistentRetry
                | Rejection::Slice
        )
    }) {
        return Err("adapter returned inconsistent jobs or invalid counters".into());
    }
    Ok(report)
}

fn publish(
    manifest: &StatisticsManifest,
    mut completed: CompletedRun,
    output: &Path,
) -> Result<AcceptanceReport, String> {
    let report = accept(manifest, &mut completed)?;
    save(
        output,
        &SavedRun {
            manifest,
            run: completed,
        },
    )
    .map_err(|e| format!("cannot publish completed data-tests run: {e}"))?;
    Ok(report)
}

pub(crate) fn save(output: &Path, saved: &impl serde::Serialize) -> std::io::Result<()> {
    let temporary = output.with_file_name(format!(".typeql-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.write(true).create_new(true).open(&temporary)?;
    let result = (|| {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, saved)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&temporary, output)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use typeql_core::statistics::{AccessScope, FORMAT_VERSION};

    #[test]
    fn only_a_matching_complete_run_replaces_the_file() {
        let manifest = StatisticsManifest {
            version: FORMAT_VERSION,
            compiler: typeql_core::ENGINE_HASH.into(),
            model: "fixture".into(),
            dialect: "sqlite".into(),
            scope: AccessScope {
                connection: "fixture".into(),
                role: "reader".into(),
                policy: "all".into(),
            },
            slice: Some("clean".into()),
            checks: vec![],
            jobs: vec![],
            subsets: vec![],
            coverage: vec![],
        };
        let mut completed = CompletedRun {
            version: manifest.version,
            compiler: manifest.compiler.clone(),
            model: manifest.model.clone(),
            dialect: manifest.dialect.clone(),
            scope: manifest.scope.clone(),
            slice: manifest.slice.clone(),
            observed_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            results: vec![],
            sources: Default::default(),
        };
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&directory).unwrap();
        let file = directory.join("run.json");
        fs::write(&file, "previous").unwrap();
        completed.scope.role = "other".into();
        assert!(publish(&manifest, completed.clone(), &file).is_err());
        completed.scope = manifest.scope.clone();
        completed.slice = Some("other".into());
        assert!(publish(&manifest, completed.clone(), &file).is_err());
        assert!(run(&manifest, &directory.join("missing"), &file).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "previous");
        completed.slice = manifest.slice.clone();
        let report = publish(&manifest, completed.clone(), &file).unwrap();
        let packet = crate::saved::wire(&report).unwrap();
        typeql_protocol::contract::validate("AcceptanceReport", &packet).unwrap();
        let bytes = fs::read(&file).unwrap();
        let saved: SavedRun = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report.run_id, saved.run.id());
        assert_eq!(
            serde_json::to_value(&saved.manifest).unwrap(),
            serde_json::to_value(&manifest).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&saved.run).unwrap(),
            serde_json::to_value(&completed).unwrap()
        );
        assert!(serde_json::from_slice::<CompletedRun>(&bytes).is_err());
        assert!(serde_json::from_value::<SavedRun>(serde_json::json!({"run":completed})).is_err());
        assert!(
            serde_json::from_value::<SavedRun>(serde_json::json!({"manifest":manifest})).is_err()
        );
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }
}
