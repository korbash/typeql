//! Client-side statistics input. Pass typed values to the owner, never file paths.
use super::{parse_duration, Result, DATA_TESTS_USAGE, SQL_USAGE};
use crate::{
    model_builder::ModelBuilder,
    saved::{self, SavedReply, SavedRequest, StatisticsInput},
    workspace::Workspace,
};
use serde_json::Value;
use std::path::Path;
use typeql_core::statistics::verification::{
    VerificationAnswer, VerificationHistory, VerificationRequest, VerificationStep,
};
use typeql_core::statistics::{AccessScope, CompletedRun, HistoryInput, StatisticsManifest};
use typeql_protocol::refresh::SchemaProfile;

/// Metadata about the independently read source. Only typed registry
/// entries cross the owner boundary, never the consumer's local path.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryInputs {
    dialect: String,
    scope: AccessScope,
    slice: String,
    registries: Vec<HistoryInput>,
}

impl HistoryInputs {
    fn validate(
        self,
        scope: &AccessScope,
        slice: &str,
        run: Option<&CompletedRun>,
    ) -> Result<Vec<HistoryInput>> {
        if SchemaProfile::try_from(self.dialect.as_str()) != Ok(SchemaProfile::Snowflake)
            || self.registries.iter().any(|r| r.profile != SchemaProfile::Snowflake)
        {
            return Err("--history-inputs requires the snowflake data-test profile".into());
        }
        if &self.scope != scope || self.slice != slice {
            return Err("--history-inputs does not match --scope and --slice".into());
        }
        if run.is_some_and(|run| {
            run.dialect != self.dialect
                || &run.scope != scope
                || run.slice.as_deref() != Some(slice)
        }) {
            return Err("--history-inputs does not match the recorded run".into());
        }
        if self.registries.is_empty() {
            return Err("--history-inputs requires at least one source registry".into());
        }
        Ok(self.registries)
    }
}

/// An archive permits revalidation across model revisions. A raw adapter
/// reply has no original contract and can only pass strict acceptance.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StatisticsFile {
    Archive(Box<crate::data_test_runner::SavedRun>),
    Raw(Box<typeql_core::statistics::CompletedRun>),
}

fn counterexamples(manifest: &StatisticsManifest, id: &str) -> Result<Value> {
    use typeql_core::statistics::Evidence;

    let check = manifest
        .checks
        .iter()
        .find(|check| check.id == id)
        .ok_or_else(|| format!("unknown data test ID {id:?}"))?;
    match &check.evidence {
        Evidence::Sql { sql, parameters } => {
            let mut text = String::new();
            if !parameters.is_empty() {
                let parameters =
                    serde_json::to_string(parameters).map_err(|error| error.to_string())?;
                text.push_str(&format!("-- parameters {parameters}\n"));
            }
            text.push_str(sql);
            Ok(Value::String(text))
        }
        Evidence::NoEvidence { reason } => Err(format!("{id}: no_evidence: {reason}")),
        Evidence::Schema { input, .. } => {
            Err(format!("{id}: requires schema metadata for {input}"))
        }
        Evidence::Freshness { input, .. } => Err(format!(
            "{id}: requires a completeness watermark for {input}"
        )),
    }
}

pub(super) fn value<'a>(args: &mut impl Iterator<Item = &'a str>, flag: &str) -> Result<&'a str> {
    args.next()
        .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn read_bytes(file: &str) -> Result<Vec<u8>> {
    std::fs::read(file).map_err(|error| format!("{file}: {error}"))
}

fn read_json<T: serde::de::DeserializeOwned>(file: &str) -> Result<T> {
    serde_json::from_slice(&read_bytes(file)?).map_err(|error| format!("{file}: {error}"))
}

#[derive(Default, Debug)]
pub(super) struct StatisticsArgs<'a> {
    scope: Option<&'a str>,
    slice: Option<&'a str>,
    history_inputs: Option<&'a str>,
    max_age: Option<u64>,
    pub run: Option<&'a str>,
}

impl<'a> StatisticsArgs<'a> {
    pub fn parse(
        &mut self,
        flag: &str,
        args: &mut impl Iterator<Item = &'a str>,
        usage: &str,
    ) -> Result<()> {
        match flag {
            "--scope" if self.scope.is_none() => self.scope = Some(value(args, flag)?),
            "--slice" if self.slice.is_none() => self.slice = Some(value(args, flag)?),
            "--history-inputs" if self.history_inputs.is_none() => {
                self.history_inputs = Some(value(args, flag)?);
            }
            "--max-age" if self.max_age.is_none() => {
                self.max_age = Some(parse_duration(flag, value(args, flag)?)?);
            }
            _ => return Err(usage.into()),
        }
        Ok(())
    }

    fn scope(&self) -> Result<AccessScope> {
        let file = self
            .scope
            .ok_or("--scope FILE is required for statistics")?;
        let scope: AccessScope = read_json(file)?;
        if [&scope.connection, &scope.role, &scope.policy]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(format!(
                "{file}: connection, role and policy must be nonempty"
            ));
        }
        Ok(scope)
    }

    fn input_slice(&self) -> Result<&str> {
        self.slice
            .ok_or_else(|| "--history-inputs requires --slice ID".into())
    }

    fn registries(
        &self,
        scope: &AccessScope,
        run: Option<&CompletedRun>,
    ) -> Result<Vec<HistoryInput>> {
        let Some(file) = self.history_inputs else {
            return Ok(Vec::new());
        };
        let slice = self.input_slice()?;
        read_json::<HistoryInputs>(file)?.validate(scope, slice, run)
    }

    pub fn validate_sql(&self) -> Result<()> {
        if self.history_inputs.is_some() {
            self.input_slice()?;
        }
        if self.run.is_none()
            && (self.scope.is_some() || self.max_age.is_some() || self.slice.is_some())
        {
            return Err(SQL_USAGE.into());
        }
        if self.run.is_some() && self.scope.is_none() {
            return Err("--statistics requires --scope FILE".into());
        }
        Ok(())
    }

    pub fn input(&self, file: &str) -> Result<Box<StatisticsInput>> {
        let scope = self.scope()?;
        let bytes = read_bytes(file)?;
        // Let serde_json decode schema version keys as u64. An untagged
        // enum buffers the keys as strings before trying the history type.
        if let Ok(history) = serde_json::from_slice(&bytes) {
            return self.history_input(history);
        }
        let input = serde_json::from_slice(&bytes).map_err(|error| format!("{file}: {error}"))?;
        let (run, original) = match input {
            StatisticsFile::Archive(saved) => (
                saved.run,
                Some(saved::OriginalManifest::Full(Box::new(saved.manifest))),
            ),
            StatisticsFile::Raw(run) => (*run, None),
        };
        Ok(Box::new(StatisticsInput {
            registries: self.registries(&scope, Some(&run))?,
            scope,
            slice: self.slice.map(str::to_owned),
            max_age: self.max_age,
            run,
            original,
        }))
    }

    fn history_input(&self, history: Box<VerificationHistory>) -> Result<Box<StatisticsInput>> {
        if self.history_inputs.is_some() {
            return Err("--history-inputs cannot be combined with a verification history".into());
        }
        let last = history
            .steps
            .last()
            .ok_or("verification history has no results")?;
        Ok(Box::new(StatisticsInput {
            registries: Vec::new(),
            scope: self.scope()?,
            slice: self.slice.map(str::to_owned),
            max_age: None,
            run: last.answer.run.clone(),
            original: Some(saved::OriginalManifest::History(history)),
        }))
    }
}

pub(super) fn data_command(w: Workspace, args: &[String]) -> Result<Value> {
    let mut args = args.iter().map(String::as_str);
    let mut stats = StatisticsArgs::default();
    let mut batch = false;
    let mut sql_id = None;
    let mut runner = None;
    let mut output = None;
    let mut history = None;
    while let Some(flag) = args.next() {
        match flag {
            "--batch" if !batch => batch = true,
            "--sql" if sql_id.is_none() => sql_id = Some(value(&mut args, flag)?),
            "--report" if stats.run.is_none() => stats.run = Some(value(&mut args, flag)?),
            "--run" if runner.is_none() => runner = Some(value(&mut args, flag)?),
            "--output" if output.is_none() => output = Some(value(&mut args, flag)?),
            "--history" if history.is_none() => history = Some(value(&mut args, flag)?),
            _ => stats.parse(flag, &mut args, DATA_TESTS_USAGE)?,
        }
    }
    if history.is_some() && stats.history_inputs.is_some() {
        return Err("--history-inputs cannot be combined with --history".into());
    }
    if sql_id.is_some() && !batch {
        return Err(DATA_TESTS_USAGE.into());
    }
    let execute = match (stats.run, batch, runner, output) {
        (Some(file), false, None, None) if history.is_none() => {
            // The report always evaluates the run against the current model.
            // Avoid transmitting an archived manifest for this strict path.
            let mut input = stats.input(file)?;
            let replay = matches!(input.original, Some(saved::OriginalManifest::History(_)));
            if !replay {
                input.original = None;
            }
            let report = ModelBuilder::shared(w)?
                .execute_saved(SavedRequest::StatisticsReport(input), || false)?
                .wire()?;
            let acceptance = if replay {
                &report["acceptance"]
            } else {
                &report
            };
            typeql_protocol::contract::validate("AcceptanceReport", acceptance)?;
            return Ok(report);
        }
        (None, true, None, None) if stats.max_age.is_none() => None,
        (None, false, Some(program), Some(file)) if stats.max_age.is_none() => {
            Some((program, file))
        }
        _ => return Err(DATA_TESTS_USAGE.into()),
    };
    if let Some(file) = history {
        let request: Box<VerificationRequest> = read_json(file)?;
        let builder = ModelBuilder::shared(w)?;
        let query = SavedRequest::VerificationManifest {
            scope: stats.scope()?,
            slice: stats.slice.ok_or("--history requires --slice ID")?.into(),
            request: request.clone(),
        };
        let SavedReply::VerificationManifest(plan) = builder.execute_saved(query, || false)? else {
            return Err("unexpected verification plan response".into());
        };
        if let Some(id) = sql_id {
            return counterexamples(&plan.manifest, id);
        }
        let Some((program, output)) = execute else {
            return saved::wire(plan);
        };
        let mut answer: VerificationAnswer =
            crate::data_test_runner::exchange(&plan, Path::new(program))?;
        crate::data_test_runner::redact(&mut answer.run);
        let VerificationRequest {
            mut history,
            interval,
        } = *request;
        history.steps.push(VerificationStep { interval, answer });
        let input = stats.history_input(Box::new(history.clone()))?;
        let report = builder
            .execute_saved(SavedRequest::StatisticsReport(input), || false)?
            .wire()?;
        typeql_protocol::contract::validate("AcceptanceReport", &report["acceptance"])?;
        crate::data_test_runner::save(Path::new(output), &history)
            .map_err(|error| format!("cannot publish verification history: {error}"))?;
        return Ok(report);
    }
    let scope = stats.scope()?;
    let request = SavedRequest::StatisticsManifest {
        registries: stats.registries(&scope, None)?,
        scope,
        slice: stats.slice.map(str::to_owned),
    };
    let SavedReply::StatisticsManifest(manifest) =
        ModelBuilder::shared(w)?.execute_saved(request, || false)?
    else {
        return Err("Unexpected statistics manifest response".into());
    };
    if let Some(id) = sql_id {
        return counterexamples(&manifest, id);
    }
    let packet = saved::wire(&manifest)?;
    typeql_protocol::contract::validate("StatisticsManifest", &packet)?;
    let Some((program, file)) = execute else {
        return Ok(packet);
    };
    // Only the invoking client runs the explicitly selected consumer adapter.
    let report = crate::data_test_runner::run(&manifest, Path::new(program), Path::new(file))?;
    let packet = saved::wire(report)?;
    typeql_protocol::contract::validate("AcceptanceReport", &packet)?;
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_inputs_are_bound_to_the_run_and_cross_the_owner_boundary() {
        let scope = AccessScope {
            connection: "c".into(),
            role: "reader".into(),
            policy: "p".into(),
        };
        let mut run: CompletedRun = serde_json::from_value(json!({
            "version": 1, "compiler": "test", "model": "m", "dialect": "snowflake",
            "scope": scope, "slice": "s1", "observed_at": 1, "results": []
        }))
        .unwrap();
        let packet = json!({
            "scope": scope, "slice": "s1", "dialect": "snowflake",
            "registries": [{
                "source": {"address":{"database":"raw","table":"T"}, "generation":"g", "version":1},
                "registry": {"previous":{}, "formats":{}, "batches":[], "confirmations":[]},
                "observed":{"1":{"0":"abc"}}
            }]
        });
        let inputs = || serde_json::from_value::<HistoryInputs>(packet.clone()).unwrap();
        let registries = inputs().validate(&scope, "s1", Some(&run)).unwrap();
        let request = SavedRequest::StatisticsManifest {
            scope: scope.clone(),
            slice: Some("s1".into()),
            registries,
        };
        let wire = saved::wire(request).unwrap();
        assert!(wire["request"]["registries"][0].get("profile").is_none());
        let decoded: SavedRequest = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(saved::wire(decoded).unwrap(), wire);
        assert_eq!(
            wire["request"]["registries"][0]["observed"]["1"]["0"],
            "abc"
        );
        assert!(inputs().validate(&scope, "s2", None).is_err());
        let mut other = inputs();
        other.scope.role = "other".into();
        assert!(other.validate(&scope, "s1", None).is_err());
        let mut other = inputs();
        other.dialect = "sqlite".into();
        assert!(other.validate(&scope, "s1", None).is_err());
        let mut other = inputs();
        other.registries[0].profile = SchemaProfile::Sqlite;
        assert!(other.validate(&scope, "s1", None).is_err());
        let mut missing = inputs();
        missing.registries.clear();
        assert!(missing.validate(&scope, "s1", None).is_err());
        run.slice = Some("s2".into());
        assert!(inputs().validate(&scope, "s1", Some(&run)).is_err());
    }

    #[test]
    fn owner_request_keeps_current_context_separate_from_reported_context() {
        let run = json!({
            "version": 1, "compiler": "test", "model": "m", "dialect": "snowflake",
            "scope": {"connection": "c", "role": "old", "policy": "p"},
            "slice": "old", "observed_at": 1, "results": []
        });
        let mut input = json!({
            "scope": {"connection": "c", "role": "current", "policy": "p"},
            "slice": "current", "run": run, "max_age": 900
        });
        let request = SavedRequest::CompileWithCost {
            request: Box::new(typeql_core::read_model::DisplayRequest {
                selector: typeql_core::read_model::DisplayTarget::File {
                    path: "project.lua".into(),
                },
                scope: None,
                max_lag: Some(0),
            }),
            budget_ms: 750,
            statistics: Some(serde_json::from_value(input.clone()).unwrap()),
        };
        let packet = saved::wire(request).unwrap();
        let SavedRequest::CompileWithCost {
            request,
            statistics: Some(stats),
            budget_ms,
        } = serde_json::from_value(packet).unwrap()
        else {
            panic!("missing cost request")
        };
        assert_eq!(request.max_lag, Some(0));
        assert_eq!(budget_ms, 750);
        assert_eq!(stats.max_age, Some(900));
        assert_eq!(stats.scope.role, "current");
        assert_eq!(stats.run.scope.role, "old");
        assert_eq!(stats.slice.as_deref(), Some("current"));
        assert_eq!(stats.run.slice.as_deref(), Some("old"));
        input["snapshot"] = json!({});
        assert!(serde_json::from_value::<StatisticsInput>(input).is_err());
    }

    #[test]
    fn archived_and_raw_files_keep_distinct_acceptance_paths() {
        let run = json!({
            "version": 1, "compiler": "test", "model": "m", "dialect": "snowflake",
            "scope": {"connection": "c", "role": "reader", "policy": "p"},
            "slice": "s1", "observed_at": 1, "results": []
        });
        let mut manifest = run.clone();
        let fields = manifest.as_object_mut().unwrap();
        fields.remove("results");
        fields.remove("observed_at");
        manifest["jobs"] = json!([]);
        manifest["checks"] = json!([]);
        manifest["subsets"] = json!([]);
        assert!(matches!(
            serde_json::from_value::<StatisticsFile>(run.clone()).unwrap(),
            StatisticsFile::Raw(_)
        ));
        let archive = json!({"run":run,"manifest":manifest});
        let StatisticsFile::Archive(saved) = serde_json::from_value(archive).unwrap() else {
            panic!("missing manifest")
        };
        let mut changed = saved.manifest.clone();
        changed.model = "another revision".into();
        assert_ne!(
            saved::manifest_digest(&saved.manifest).unwrap(),
            saved::manifest_digest(&changed).unwrap()
        );
    }

    #[test]
    fn batch_sql_selects_exact_id_and_reports_missing_evidence() {
        let manifest: StatisticsManifest = serde_json::from_value(json!({
            "version": 1, "compiler": "test", "model": "m", "dialect": "snowflake",
            "scope": {"connection": "c", "role": "reader", "policy": "p"},
            "slice": "s1", "jobs": [], "subsets": [],
            "checks": [
                {"id":"a.more","kind":"equation","declarations":[],"guarantee":"same amount",
                 "prerequisites":[],"unit":"facts","evidence":{"kind":"sql","sql":"SELECT 1","parameters":[]}},
                {"id":"a","kind":"reference","declarations":[],"guarantee":"known user",
                 "prerequisites":[],"unit":"facts","evidence":{"kind":"no_evidence","reason":"missing reference keys"}}
            ]
        })).unwrap();
        assert_eq!(counterexamples(&manifest, "a.more").unwrap(), "SELECT 1");
        assert!(counterexamples(&manifest, "a.m").is_err());
        assert_eq!(
            counterexamples(&manifest, "a").unwrap_err(),
            "a: no_evidence: missing reference keys"
        );
    }
}
