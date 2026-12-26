//! The accepted states of a history: their physical roles, the branches they
//! belong to and the evidence that connects their publications.
use super::{acceptance::require, *};
use std::collections::{BTreeMap, BTreeSet};

/// A reference must resolve against this family at its published address.
/// The ordered physical key also describes an empty, as yet absent history.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryTarget {
    pub address: Address,
    pub key: Vec<String>,
    pub identity: String,
}

/// Stable per-target check ID shared by the compiler and executor.
pub fn family_reference_id(target: &Address) -> String {
    format!("family_reference_{}", target.stage_suffix())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryContract {
    /// Stable family identity, independent of the set of live branches.
    pub identity: String,
    /// Physical ID components in logical role order. Unit has no columns.
    /// A state's row key appends the revision to this sequence.
    pub key: Vec<String>,
    pub revision: String,
    pub version: String,
    pub generation: String,
    pub batch_id: String,
    /// Branch -> payload slot -> nullable on this branch, before union.
    /// Families store every selected label, including -1. Only a legacy
    /// history represents Deleted by NULL and an empty payload.
    pub branches: BTreeMap<i64, BTreeMap<String, bool>>,
    /// Equations on each branch, independent of projections on other versions.
    pub branch_formulas: BTreeMap<i64, BTreeMap<String, String>>,
    /// How rows of the input are decoded into these branches.
    pub decoding: String,
    /// tq.family selects a version from the document. Omit both new
    /// fields on legacy contracts to preserve sealed plan fingerprints.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub family: bool,
    /// Accepted histories needed to check references on the common cut.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<HistoryTarget>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEvidence {
    pub version: u32,
    /// Includes the previous evidence and the pinned batches.
    pub digest: String,
}

impl Definition {
    pub fn protocol_version(&self) -> u32 {
        if self.history.is_some() {
            HISTORY_VERSION
        } else {
            VERSION
        }
    }
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl RefreshPlan {
    pub fn history_evidence(&self) -> Result<Option<HistoryEvidence>, String> {
        if self.definition.history.is_none() {
            return Ok(None);
        }
        let state = self
            .request
            .discovery
            .as_ref()
            .ok_or("missing history discovery")?;
        let [input] = state.intervals.as_slice() else {
            return Err("history requires one raw registry".into());
        };
        let prior = state.previous.as_ref().and_then(|r| r.history.as_ref());
        if self.action == Action::Verify {
            return prior
                .cloned()
                .map(Some)
                .ok_or("missing previous history evidence".into());
        }
        Ok(Some(HistoryEvidence {
            version: HISTORY_VERSION,
            digest: fingerprint(&(
                "history evidence",
                HISTORY_VERSION,
                prior,
                &self.request.dialect,
                &state.scope,
                &self.definition,
                &input.from,
                &input.to,
                &input.batches,
            )),
        }))
    }
}

impl RefreshReceipt {
    /// Structural checks for previously published heads. Recovery also
    /// recomputes the exact proof from the original sealed plan.
    pub fn validate_history_evidence(&self) -> Result<(), String> {
        require(
            self.version == self.definition.protocol_version(),
            "unexpected refresh receipt version",
        )?;
        match (&self.definition.history, &self.history) {
            (None, None) => Ok(()),
            (Some(_), Some(evidence)) => {
                require(
                    evidence.version == HISTORY_VERSION
                        && digest(&evidence.digest)
                        && self.counters.deleted == 0
                        && self.counters.updated == 0
                        && self.counters.written == self.counters.inserted
                        && self.counters.inserted == self.counters.operations,
                    "invalid history evidence or non-append publication",
                )
            }
            _ => Err("missing or unexpected history evidence".into()),
        }
    }
}

impl Definition {
    pub fn preserves_history(&self, old: &Self) -> bool {
        let (Some(new), Some(previous)) = (&self.history, &old.history) else {
            return false;
        };
        new.identity == previous.identity
            && new.family == previous.family
            && old.domain == self.domain
            && old.refresh_semantics == self.refresh_semantics
            && new.key == previous.key
            && new.revision == previous.revision
            && new.batch_id == previous.batch_id
            && new.generation == previous.generation
            && new.version == previous.version
            && self.same_row_key(old)
            && previous.branches.iter().all(|(version, fields)| {
                new.branches.get(version).is_some_and(|next| {
                    fields.keys().all(|name| next.contains_key(name))
                        && next.keys().all(|name| {
                            fields.contains_key(name)
                                || self
                                    .slots
                                    .iter()
                                    .find(|s| &s.name == name)
                                    .is_some_and(|slot| {
                                        matches!(self.history_copy_source(old, slot), Ok(Some(_)))
                                    })
                        })
                })
            })
            && old.slots.iter().all(|slot| self.slots.contains(slot))
    }
}

impl Definition {
    /// Whether both definitions read one family from one input into columns
    /// of the same meaning. Only then can the states accepted under `old` be
    /// compared with this reading. Branches and the decoding may differ.
    pub fn rereads(&self, old: &Self) -> bool {
        let (Some(new), Some(previous)) = (&self.history, &old.history) else {
            return false;
        };
        let mut expected = Self {
            address: self.address.clone(),
            contract: self.contract.clone(),
            catalogs: self.catalogs.clone(),
            slots: self.slots.clone(),
            max_lag: self.max_lag,
            ..old.clone()
        };
        expected.history = Some(HistoryContract {
            branches: new.branches.clone(),
            branch_formulas: new.branch_formulas.clone(),
            decoding: new.decoding.clone(),
            ..previous.clone()
        });
        expected == *self
            && old.slots.iter().all(|slot| {
                self.slots.iter().all(|next| next.name != slot.name || next == slot)
            })
    }
}

impl HistoryContract {
    pub(super) fn validate(&self, d: &Definition) -> Result<(), String> {
        require(
            self.revision == "revision",
            "history requires the exact revision column",
        )?;
        let slots = d
            .slots
            .iter()
            .map(|s| (&s.name, s))
            .collect::<BTreeMap<_, _>>();
        let mut roles = BTreeSet::new();
        let mut formulas = BTreeSet::new();
        let mut role = |name: &String, ty: Option<&str>, nullable| {
            slots.get(name).is_some_and(|s| {
                s.nullable == nullable
                    && ty.is_none_or(|ty| s.ty == ty)
                    && roles.insert(name.clone())
                    && formulas.insert(&s.formula)
            })
        };
        require(
            d.mode == Mode::Ingest
                && d.every.is_none()
                && d.single_row.is_none()
                && !self.identity.trim().is_empty()
                && !d.contract.trim().is_empty()
                && d.key.iter().eq(self.key.iter().chain([&self.revision]))
                && self.key.iter().all(|name| {
                    role(name, None, false)
                        && matches!(
                            slots[name].ty.as_str(),
                            "bool"
                                | "int"
                                | "decimal"
                                | "double"
                                | "text"
                                | "date"
                                | "timestamp"
                                | "time"
                                | "duration"
                        )
                })
                && role(&self.revision, None, false)
                && matches!(
                    slots[&self.revision].ty.as_str(),
                    "int"
                        | "decimal"
                        | "double"
                        | "text"
                        | "date"
                        | "timestamp"
                        | "time"
                        | "duration"
                )
                && role(&self.version, Some("int"), !self.family)
                && role(&self.generation, Some("text"), false)
                && role(&self.batch_id, Some("int"), false),
            "invalid history identity, row key, revision or batch roles",
        )?;
        let mut targets = BTreeSet::new();
        let mut identities = BTreeSet::new();
        require(
            self.targets.iter().all(|target| {
                let mut key = BTreeSet::new();
                self.family
                    && target.address.valid()
                    && targets.insert(&target.address)
                    && !target.identity.trim().is_empty()
                    && identities.insert(&target.identity)
                    && target
                        .key
                        .iter()
                        .all(|s| !s.trim().is_empty() && key.insert(s))
                    && (target.address == d.address) == (target.identity == self.identity)
                    && (target.address != d.address || target.key == self.key)
            }),
            "invalid or duplicate family reference target",
        )?;
        require(
            self.branches.keys().any(|label| *label > 0)
                && !self.branches.contains_key(&0)
                && !self.decoding.trim().is_empty()
                && self.branches.keys().eq(self.branch_formulas.keys()),
            "history requires a live branch, nonzero labels and a complete decoder",
        )?;
        if self.family {
            // The compiler verifies the singleton type of the JSON marker.
            require(
                self.branches
                    .get(&DELETED)
                    .is_none_or(|fields| fields.values().any(|nullable| !nullable)),
                "family deletion requires a non-null marker",
            )?;
        } else {
            require(
                self.branches.keys().all(|label| *label >= ERROR)
                    && self.branches.get(&DELETED).is_some_and(BTreeMap::is_empty),
                "legacy history requires an empty Deleted branch and at most one error format",
            )?;
        }
        let mut payload = BTreeSet::new();
        for (version, fields) in &self.branches {
            let equations = &self.branch_formulas[version];
            require(
                fields.keys().eq(equations.keys())
                    && equations.values().all(|v| !v.trim().is_empty()),
                "invalid history branch or equations",
            )?;
            for name in fields.keys() {
                require(
                    slots
                        .get(name)
                        .is_some_and(|s| !formulas.contains(&s.formula)),
                    "unknown or reserved slot in history payload",
                )?;
                payload.insert(name);
            }
        }
        for name in &payload {
            // A slot omitted from even one format must represent absence.
            require(
                slots[name].nullable
                    || self
                        .branches
                        .values()
                        .all(|fields| fields.get(*name) == Some(&false)),
                "required history payload slot missing or nullable in a branch",
            )?;
        }
        require(
            d.slots.iter().all(|s| {
                payload.contains(&s.name)
                    || roles.contains(&s.name)
                    || roles.iter().any(|name| {
                        let role = slots[name];
                        s.formula == role.formula && s.ty == role.ty && s.nullable == role.nullable
                    })
            }),
            "unbound history column",
        )
    }
}

impl Definition {
    pub fn history_copy_source<'a>(
        &self,
        old: &'a Self,
        slot: &Slot,
    ) -> Result<Option<&'a Slot>, String> {
        let (Some(new), Some(previous)) = (&self.history, &old.history) else {
            return Ok(None);
        };
        let equivalent = |s: &&Slot| {
            s.formula == slot.formula
                && s.ty == slot.ty
                && s.nullable == slot.nullable
                && self.slots.contains(s)
                && previous.branches.iter().all(|(v, fields)| {
                    new.branches
                        .get(v)
                        .zip(new.branch_formulas.get(v))
                        .zip(previous.branch_formulas.get(v))
                        .is_some_and(|((current, formulas), before)| {
                            fields.get(&s.name) == current.get(&slot.name)
                                && before.get(&s.name) == formulas.get(&slot.name)
                        })
                })
        };
        let source = old.slots.iter().filter(equivalent).min_by_key(|s| &s.name);
        if source.is_none()
            && (!slot.nullable
                || previous.branches.keys().any(|v| {
                    new.branches
                        .get(v)
                        .is_some_and(|fields| fields.contains_key(&slot.name))
                }))
        {
            return Err(format!(
                "{}: no proven history copy or absent branch field",
                slot.name
            ));
        }
        Ok(source)
    }
}

impl RefreshPlan {
    pub(super) fn validate_history_migration(&self, old: &Definition) -> Result<(), String> {
        let new = &self.definition;
        let migration = &self.migration;
        require(
            new.preserves_history(old),
            "incompatible history definition or dropped branch",
        )?;
        let changed = old.history != new.history
            || old.catalogs != new.catalogs
            || old.contract != new.contract;
        let mut copies = BTreeMap::new();
        let mut added = BTreeSet::new();
        for slot in &new.slots {
            if old.slots.iter().any(|prior| prior.name == slot.name) {
                continue;
            }
            added.insert(&slot.name);
            if let Some(source) = new.history_copy_source(old, slot)? {
                copies.insert(slot.name.clone(), source.name.clone());
            }
        }
        require(
            migration.transitions == changed
                && copies == migration.copies
                && added.len() == migration.added.len()
                && added.len() == migration.backfill.len()
                && added == migration.added.iter().collect()
                && added == migration.backfill.iter().collect()
                && ((!changed && added.is_empty())
                    || self.jobs.first().is_some_and(|j| j.role == JobRole::Check)),
            "inconsistent history migration or missing validation of retained states",
        )
    }

    pub(super) fn accept_history_results(
        &self,
        d: &Discovery,
        receipt: &RefreshReceipt,
    ) -> Result<(), String> {
        let counts = &receipt.counters;
        let mut batches = d.intervals.iter().flat_map(|i| &i.batches);
        let mut total = 0u64;
        for (job, result) in self.jobs.iter().zip(&receipt.results) {
            require(job.id == result.id, "mismatched history job result")?;
            match job.role {
                JobRole::Check | JobRole::PairCheck(_) => {
                    require(result.rows == 0, "cannot publish failed history checks")?
                }
                // The decoder keeps every row of the batch, including those
                // that fit no branch. A lost row cannot go unnoticed.
                JobRole::Decode { batch: id } => {
                    let batch = batches.clone().next().ok_or("missing history batch")?;
                    require(
                        batch.batch_id == id && result.rows == batch.rows,
                        "decoded rows disagree with the batch registry",
                    )?;
                }
                JobRole::Patch { batch: Some(id) } => {
                    let batch = batches.next().ok_or("missing history batch")?;
                    require(
                        batch.batch_id == id && result.rows == batch.rows,
                        "impossible number of new history pairs",
                    )?;
                    total = total
                        .checked_add(result.rows)
                        .ok_or("history insert count overflow")?;
                }
                _ => return Err("unexpected history job role".into()),
            }
        }
        require(
            batches.next().is_none()
                && total == counts.inserted
                && counts.rows_before.checked_add(total) == Some(counts.rows_after),
            "history patch counts disagree with appended rows",
        )
    }
}

impl HistoryContract {
    /// A collision witness never includes the payload.
    pub fn pair_fields(&self) -> Vec<String> {
        let mut fields = self.key.clone();
        fields.extend([
            self.revision.clone(),
            self.version.clone(),
            self.batch_id.clone(),
        ]);
        fields
    }
}

impl RefreshPlan {
    /// For inverse checks, the branch tag and projected unique fields.
    pub fn current_fields(&self) -> &[Slot] {
        let image = self.definition.address.key_image();
        self.check_reads
            .iter()
            .find(|(a, _)| *a == self.definition.address || *a == image)
            .map_or(&[], |(_, slots)| slots)
    }
}
