//! Consumer attestations are scoped to this completed run. Neither a declared
//! lag nor the timestamp of a successful job is a completeness watermark.
use super::{CheckResult, CompletedRun, Evidence, Job, Rejection, StatisticsManifest};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEvidence {
    /// Certificate of membership in a reproducible snapshot of all inputs.
    /// For a derived table this includes the versions used to produce it.
    pub slice: Option<String>,
    /// Unix seconds through which **all** upstream changes are accounted for.
    /// If one upstream watermark is unknown this must be absent.
    pub complete_through: Option<u64>,
    pub schema: Option<SchemaEvidence>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaEvidence {
    pub exists: bool,
    /// Complete catalog response restricted to requested, present columns.
    /// Omit the entire schema if the catalog cannot establish presence.
    pub columns: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FreshnessMeasurement {
    pub max_lag: u64,
    pub complete_through: u64,
    pub age: u64,
}

fn unavailable(reason: &str) -> Rejection {
    Rejection::NoEvidence {
        reason: reason.into(),
    }
}

fn missing(reason: &str) -> CheckResult {
    CheckResult::NoEvidence {
        reason: unavailable(reason),
    }
}

fn verdict(valid: bool) -> CheckResult {
    if valid {
        CheckResult::Pass { violations: 0 }
    } else {
        CheckResult::Fail { violations: 1 }
    }
}

fn carrier(value: &str) -> bool {
    matches!(
        value,
        "boolean"
            | "integer"
            | "number"
            | "double"
            | "string"
            | "date"
            | "datetime"
            | "time"
            | "any"
            | "array"
            | "object"
            | "json"
            | "unknown"
            | "unreadable"
    )
}

impl SchemaEvidence {
    fn evaluate(&self, columns: &BTreeMap<String, String>) -> CheckResult {
        if !self.exists {
            return verdict(false);
        }
        let mut unknown = false;
        for (name, expected) in columns {
            let Some(actual) = self.columns.get(name) else {
                return verdict(false);
            };
            // Data constraints (including integrality and nullability) are
            // tested independently on rows, using their unrefined carriers.
            match (expected.as_str(), actual.as_str()) {
                (_, "unreadable") => return verdict(false),
                ("unknown", _) | (_, "unknown") => unknown = true,
                ("number", "integer") | ("integer", "number") | ("datetime", "date") => (),
                // A compatible carrier is only a prerequisite. The value
                // check must still establish shape and role types on rows.
                ("json_text", "string" | "json")
                | ("json_variant", "any" | "json")
                | ("json_object" | "json_array", "any" | "json" | "string")
                | ("json_object", "object")
                | ("json_array", "array") => (),
                (a, b) if a == b => (),
                _ => return verdict(false),
            }
        }
        if unknown {
            missing("physical column representation is unknown")
        } else {
            verdict(true)
        }
    }
}

impl CompletedRun {
    /// Reject unrelated metadata even if the run also contains valid evidence.
    pub(super) fn check_sources(&self, manifest: &StatisticsManifest) -> Result<(), Rejection> {
        if self.sources.is_empty() {
            return Ok(());
        }
        let mut allowed: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for job in &manifest.jobs {
            for input in job.inputs.keys() {
                allowed.entry(input).or_default();
            }
        }
        for check in &manifest.checks {
            match &check.evidence {
                Evidence::Schema { input, columns } => {
                    allowed
                        .entry(input)
                        .or_default()
                        .extend(columns.keys().map(String::as_str));
                }
                Evidence::Freshness { input, .. } => {
                    allowed.entry(input).or_default();
                }
                _ => (),
            }
        }
        for (input, source) in &self.sources {
            let requested = allowed.get(input.as_str()).ok_or(Rejection::Shape)?;
            if let Some(schema) = &source.schema {
                if (!schema.exists && !schema.columns.is_empty())
                    || schema
                        .columns
                        .iter()
                        .any(|(name, kind)| !requested.contains(name.as_str()) || !carrier(kind))
                {
                    return Err(Rejection::Shape);
                }
            }
        }
        Ok(())
    }

    /// The run ID cannot certify which data versions a comparison read.
    /// A single missing input invalidates that comparison, not unrelated jobs.
    pub(super) fn check_slice(&self, job: &Job) -> Result<(), Rejection> {
        let slice = self.slice.as_deref().filter(|s| !s.trim().is_empty());
        if job.inputs.len() > 1 && slice.is_none() {
            return Err(unavailable("no reproducible slice for comparison"));
        }
        for input in job.inputs.keys() {
            match self.sources.get(input).and_then(|s| s.slice.as_deref()) {
                Some(actual) if Some(actual) == slice => (),
                None if job.inputs.len() == 1 => (),
                Some(_) => return Err(unavailable(&format!("inconsistent slice for {input}"))),
                None => return Err(unavailable(&format!("unconfirmed slice for {input}"))),
            }
        }
        Ok(())
    }

    pub(super) fn freshness(&self, evidence: &Evidence) -> Option<FreshnessMeasurement> {
        let Evidence::Freshness { input, max_lag } = evidence else {
            return None;
        };
        let source = self.sources.get(input)?;
        if source.slice.is_some() && source.slice != self.slice {
            return None;
        }
        let complete_through = source.complete_through?;
        let age = self.observed_at.checked_sub(complete_through)?;
        Some(FreshnessMeasurement {
            max_lag: *max_lag,
            complete_through,
            age,
        })
    }

    pub(super) fn evaluate(&self, evidence: &Evidence) -> Option<CheckResult> {
        Some(match evidence {
            Evidence::Schema { input, columns } => match self.sources.get(input) {
                Some(s) if s.slice.is_some() && s.slice != self.slice => {
                    missing("physical schema belongs to another slice")
                }
                Some(SourceEvidence {
                    schema: Some(schema),
                    ..
                }) => schema.evaluate(columns),
                _ => missing("physical schema unavailable"),
            },
            Evidence::Freshness { input, .. } => match self.freshness(evidence) {
                Some(value) => verdict(value.age <= value.max_lag),
                None if self
                    .sources
                    .get(input)
                    .is_some_and(|s| s.slice.is_some() && s.slice != self.slice) =>
                {
                    missing("completeness watermark belongs to another slice")
                }
                None if self
                    .sources
                    .get(input)
                    .and_then(|s| s.complete_through)
                    .is_some() =>
                {
                    CheckResult::Error {
                        reason: Rejection::Future,
                    }
                }
                None => missing("no confirmed completeness watermark for all upstream inputs"),
            },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statistics::{AccessScope, FORMAT_VERSION};

    fn run() -> CompletedRun {
        CompletedRun {
            version: FORMAT_VERSION,
            compiler: "test".into(),
            model: "model".into(),
            dialect: "test".into(),
            scope: AccessScope {
                connection: "test".into(),
                role: "role".into(),
                policy: "policy".into(),
            },
            slice: Some("abc".into()),
            observed_at: 12 * 3600,
            results: vec![],
            sources: BTreeMap::new(),
        }
    }

    #[test]
    fn only_a_confirmed_boundary_measures_age() {
        let mut run = run();
        let evidence = Evidence::Freshness {
            input: "wide".into(),
            max_lag: 7200,
        };
        assert!(matches!(
            run.evaluate(&evidence),
            Some(CheckResult::NoEvidence { .. })
        ));
        run.sources.insert(
            "wide".into(),
            SourceEvidence {
                slice: run.slice.clone(),
                complete_through: Some(10 * 3600),
                schema: None,
            },
        );
        assert_eq!(run.freshness(&evidence).unwrap().age, 7200);
        assert_eq!(run.evaluate(&evidence), Some(verdict(true)));
        run.observed_at += 1;
        assert_eq!(run.evaluate(&evidence), Some(verdict(false)));
        run.observed_at = 0;
        assert_eq!(
            run.evaluate(&evidence),
            Some(CheckResult::Error {
                reason: Rejection::Future
            })
        );
        run.sources.get_mut("wide").unwrap().complete_through = None;
        assert!(matches!(
            run.evaluate(&evidence),
            Some(CheckResult::NoEvidence { .. })
        ));
    }

    #[test]
    fn comparison_needs_all_inputs_on_the_same_slice() {
        let mut run = run();
        let mut job = Job {
            id: "comparison".into(),
            sql: String::new(),
            parameters: vec![],
            inputs: BTreeMap::from([("deals".into(), "d".into()), ("wide".into(), "w".into())]),
            columns: vec![],
        };
        run.sources.insert(
            "wide".into(),
            SourceEvidence {
                slice: run.slice.clone(),
                ..Default::default()
            },
        );
        assert!(matches!(
            run.check_slice(&job),
            Err(Rejection::NoEvidence { .. })
        ));
        run.sources.insert(
            "deals".into(),
            SourceEvidence {
                slice: Some("xyz".into()),
                ..Default::default()
            },
        );
        assert!(matches!(
            run.check_slice(&job),
            Err(Rejection::NoEvidence { .. })
        ));
        run.sources.get_mut("deals").unwrap().slice = run.slice.clone();
        assert_eq!(run.check_slice(&job), Ok(()));
        run.slice = None;
        assert!(matches!(
            run.check_slice(&job),
            Err(Rejection::NoEvidence { .. })
        ));
        job.inputs.remove("wide");
        assert!(matches!(
            run.check_slice(&job),
            Err(Rejection::NoEvidence { .. })
        ));
        run.sources.clear();
        assert_eq!(run.check_slice(&job), Ok(()));
    }

    #[test]
    fn an_explicit_document_format_constrains_the_physical_carrier() {
        for (format, carrier, matches) in [
            ("json_text", "string", true),
            ("json_text", "any", false),
            ("json_variant", "any", true),
            ("json_variant", "string", false),
            ("json_object", "any", true),
            ("json_object", "string", true),
            ("json_variant", "json", true),
        ] {
            let schema = SchemaEvidence {
                exists: true,
                columns: BTreeMap::from([("D".into(), carrier.into())]),
            };
            let expected = BTreeMap::from([("D".into(), format.into())]);
            assert_eq!(schema.evaluate(&expected), verdict(matches), "{format} {carrier}");
        }
    }

    #[test]
    fn distinguish_unavailable_metadata_from_missing_or_incompatible_columns() {
        let mut run = run();
        let schema = Evidence::Schema {
            input: "deals".into(),
            columns: BTreeMap::from([("id".into(), "number".into())]),
        };
        assert!(matches!(
            run.evaluate(&schema),
            Some(CheckResult::NoEvidence { .. })
        ));
        let mut catalog = SchemaEvidence {
            exists: false,
            columns: BTreeMap::new(),
        };
        for (exists, kind, expected) in [
            (false, None, false),
            (true, None, false),
            (true, Some("string"), false),
            (true, Some("unreadable"), false),
            (true, Some("integer"), true),
        ] {
            catalog.exists = exists;
            if let Some(kind) = kind {
                catalog.columns.insert("id".into(), kind.into());
            }
            run.sources.entry("deals".into()).or_default().schema = Some(catalog.clone());
            assert_eq!(run.evaluate(&schema), Some(verdict(expected)));
        }
    }
}
