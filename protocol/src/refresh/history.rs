//! Raw rows stay in the database. A batch summary binds each physical
//! input to its original schema during acceptance and independent audits.
use super::{acceptance::require, *};
use std::collections::{BTreeMap, BTreeSet};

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
    /// Deleted has label zero and an empty payload.
    pub branches: BTreeMap<u64, BTreeMap<String, bool>>,
    /// Equations on each branch, independent of projections on other versions.
    pub branch_formulas: BTreeMap<u64, BTreeMap<String, String>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySchema {
    pub version: u64,
    pub address: Address,
    /// All physical columns, including _batch_id, revision and unused columns.
    pub layout: BTreeMap<String, SchemaColumn>,
    /// ID components (mapped to themselves) and payload slots. Read revision directly.
    pub columns: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryPart {
    pub version: u64,
    pub schema_version: u64,
    pub rows: u64,
    /// Common v2 SHA-256 encoding. All intermediate digests are 64 lowercase
    /// hex bytes. Hash each typed cell, then concatenate the cell digests in
    /// layout key order and hash the row. Sort these row digests with repeats,
    /// hash each consecutive block of up to 4096, then hash the concatenated
    /// block digests. Empty parts use SHA-256 of the empty string.
    /// Omitted for an immutable Snowflake delivery attested by its loader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryBatch {
    pub batch_id: u64,
    pub breaking: bool,
    pub published_at: u64,
    pub published_at_nanos: u32,
    /// Physical observations reconstructed from SCHEMAS and the batch rows.
    pub parts: Vec<HistoryPart>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRegistry {
    /// Set only by the trusted Snowflake adapter. An absent hash alone
    /// never changes the validation rules for a delivery.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trusted: bool,
    pub previous: BTreeMap<u64, SchemaRef>,
    pub formats: BTreeMap<u64, HistorySchema>,
    pub batches: Vec<HistoryBatch>,
    pub confirmations: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEvidence {
    pub version: u32,
    pub latest: BTreeMap<u64, SchemaRef>,
    /// Includes the previous evidence, pinned manifests and schema decisions.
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

impl HistorySchema {
    pub fn reference(&self, source: &Address, schema_version: u64) -> SchemaRef {
        SchemaRef {
            schema_version,
            format: fingerprint(&(
                "history schema",
                HISTORY_VERSION,
                source,
                schema_version,
                self,
            )),
        }
    }
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl HistoryBatch {
    /// Drop legacy hashes on the in-memory copy, leaving original receipts
    /// and sealed plans untouched.
    pub fn trust_counts(&mut self) {
        for part in &mut self.parts {
            part.content_hash = None;
        }
    }

    pub fn content_hash(&self) -> Result<String, String> {
        self.manifest_rows(false)?;
        let mut parts: Vec<_> = self.parts.iter().filter(|part| part.rows > 0).collect();
        parts.sort_unstable_by_key(|part| part.schema_version);
        let mut digest = Sha256::new();
        for part in parts {
            digest.update(
                part.content_hash
                    .as_deref()
                    .ok_or("missing history content hash")?
                    .as_bytes(),
            );
        }
        Ok(format!("{:x}", digest.finalize()))
    }

    pub(super) fn manifest_rows(&self, trusted: bool) -> Result<u64, String> {
        require(
            !trusted || !self.parts.is_empty(),
            "trusted batch requires explicit parts",
        )?;
        require(
            self.parts.windows(2).all(|p| p[0].version < p[1].version),
            "history batch requires a sorted manifest with unique versions",
        )?;
        static EMPTY: std::sync::LazyLock<String> =
            std::sync::LazyLock::new(|| format!("{:x}", Sha256::digest([])));
        let mut rows = 0u64;
        for part in &self.parts {
            require(part.schema_version > 0, "missing history schema version")?;
            match (&part.content_hash, trusted) {
                (None, true) => {}
                (Some(hash), false) if digest(hash) && (part.rows == 0) == (hash == &*EMPTY) => {}
                _ => return Err("invalid history content hash".into()),
            }
            rows = rows
                .checked_add(part.rows)
                .ok_or("history batch row count overflow")?;
        }
        Ok(rows)
    }
}

impl HistoryRegistry {
    pub fn summaries(&self, source: &Address) -> Result<Vec<Batch>, String> {
        let formats = self
            .formats
            .iter()
            .map(|(&number, schema)| (number, schema.reference(source, number)))
            .collect::<BTreeMap<_, _>>();
        self.batches
            .iter()
            .map(|batch| {
                let rows = batch.manifest_rows(self.trusted)?;
                let mut selected = Vec::new();
                for part in &batch.parts {
                    let schema = self
                        .formats
                        .get(&part.schema_version)
                        .ok_or("missing history schema")?;
                    require(
                        schema.version == part.version,
                        "history schema version does not match the part",
                    )?;
                    selected.push(&formats[&part.schema_version]);
                }
                Ok(Batch {
                    batch_id: batch.batch_id,
                    breaking: batch.breaking,
                    published_at: batch.published_at,
                    published_at_nanos: batch.published_at_nanos,
                    rows,
                    fingerprint: fingerprint(&(
                        "history batch",
                        HISTORY_VERSION,
                        source,
                        batch,
                        selected,
                    )),
                })
            })
            .collect()
    }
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
        let registry = state.history.as_ref().ok_or("missing history registry")?;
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
        let mut latest = registry.previous.clone();
        for part in registry.batches.iter().flat_map(|b| &b.parts) {
            let schema = registry
                .formats
                .get(&part.schema_version)
                .ok_or("missing history schema")?;
            latest.insert(
                part.version,
                schema.reference(&input.to.address, part.schema_version),
            );
        }
        Ok(Some(HistoryEvidence {
            version: HISTORY_VERSION,
            latest,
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
                &self.schema_changes,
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
            (Some(history), Some(evidence)) => {
                let mut schemas = BTreeSet::new();
                require(
                    evidence.version == HISTORY_VERSION
                        && digest(&evidence.digest)
                        && evidence.latest.iter().all(|(branch, schema)| {
                            history.branches.contains_key(branch)
                                && schema.schema_version > 0
                                && schemas.insert(schema.schema_version)
                                && digest(&schema.format)
                        })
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
                && role(&self.version, Some("int"), true)
                && role(&self.generation, Some("text"), false)
                && role(&self.batch_id, Some("int"), false),
            "invalid history identity, row key, revision or batch roles",
        )?;
        require(
            self.branches.len() >= 2
                && self.branches.get(&0).is_some_and(BTreeMap::is_empty)
                && self.branches.keys().eq(self.branch_formulas.keys()),
            "history requires live branches and an empty Deleted branch",
        )?;
        let mut payload = BTreeSet::new();
        for (version, fields) in &self.branches {
            let equations = &self.branch_formulas[version];
            require(
                *version <= i64::MAX as u64
                    && fields.keys().eq(equations.keys())
                    && equations.values().all(|v| !v.trim().is_empty()),
                "invalid history branch or equations",
            )?;
            for name in fields.keys() {
                require(
                    slots
                        .get(name)
                        .is_some_and(|s| s.nullable && !formulas.contains(&s.formula)),
                    "unknown, required or reserved slot in history payload",
                )?;
                payload.insert(name);
            }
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
                JobRole::Check | JobRole::PairCandidates | JobRole::PairCheck(_) => {
                    require(result.rows == 0, "cannot publish failed history checks")?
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

    /// Structural copies read the same role. Distinct payload copies are
    /// checked independently, including on superseded observations.
    pub fn project(
        &self,
        slots: &[Slot],
        schema: &HistorySchema,
        generation: &str,
        batch: &str,
        version: &str,
        read: impl Fn(&str) -> String,
    ) -> Result<String, String> {
        Ok(self
            .project_fields(slots, schema, generation, batch, version, read)?
            .join(", "))
    }

    /// Keep expressions separate so a consumer can select a subset without parsing SQL.
    pub fn project_fields(
        &self,
        slots: &[Slot],
        schema: &HistorySchema,
        generation: &str,
        batch: &str,
        version: &str,
        read: impl Fn(&str) -> String,
    ) -> Result<Vec<String>, String> {
        let branch = self
            .branches
            .get(&schema.version)
            .ok_or("unknown history branch")?;
        let mut roles = BTreeMap::new();
        for name in self.key.iter().chain([
            &self.version,
            &self.batch_id,
            &self.revision,
            &self.generation,
        ]) {
            let slot = slots
                .iter()
                .find(|s| s.name == *name)
                .ok_or("missing history role")?;
            roles.insert(&slot.formula, name);
        }
        let mut fields = Vec::with_capacity(slots.len());
        for slot in slots {
            let name = roles.get(&slot.formula).copied().unwrap_or(&slot.name);
            fields.push(if name == &self.generation {
                generation.to_owned()
            } else if name == &self.batch_id {
                batch.to_owned()
            } else if name == &self.version {
                version.to_owned()
            } else if name == &self.revision {
                read(name)
            } else if let Some(raw) = schema.columns.get(name) {
                read(raw)
            } else if branch.contains_key(name) || self.key.contains(name) {
                return Err(format!("missing history mapping for {name}"));
            } else {
                "NULL".into()
            });
        }
        Ok(fields)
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
