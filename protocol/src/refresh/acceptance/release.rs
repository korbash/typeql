//! One immutable database snapshot, including the actual recipe of each
//! published result. No batches, SQL or jobs are requested by this operation.
use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRequest {
    pub version: u32,
    // A v1 SQLite request must retain its exact serialized fingerprint.
    #[serde(default = "sqlite", skip_serializing_if = "is_sqlite")]
    pub dialect: String,
    pub compiler: String,
    pub build: String,
    pub scope: AccessScope,
    pub targets: BTreeMap<String, Address>,
    /// A removed writer must not silently become an ordinary input.
    pub ordinary: BTreeSet<Address>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseSnapshot {
    pub version: u32,
    pub request_id: String,
    pub scope: AccessScope,
    /// Content identity of the prepared tables in this access scope.
    pub pin: String,
    /// In request order, one cut per target. Independent cuts can lag.
    pub heads: Vec<RefreshReceipt>,
    /// One proof per managed position, including historical versions used
    /// by lagging heads. Sorted by position for a stable release ID.
    pub publications: Vec<AppliedInput>,
}

fn sqlite() -> String {
    SchemaProfile::Sqlite.as_str().into()
}

fn is_sqlite(dialect: &str) -> bool {
    dialect == SchemaProfile::Sqlite.as_str()
}

impl ReleaseRequest {
    pub fn validate(&self) -> Result<(), String> {
        let profile = SchemaProfile::try_from(self.dialect.as_str())?;
        let mut seen = BTreeSet::new();
        require(
            self.version == VERSION
                && !self.compiler.is_empty()
                && !self.build.is_empty()
                && !self.scope.connection.trim().is_empty()
                && !self.scope.role.trim().is_empty()
                && !self.scope.policy.trim().is_empty()
                && !self.targets.is_empty()
                && self.targets.iter().all(|(name, address)| {
                    !name.is_empty() && address.valid() && seen.insert(profile.key(address))
                })
                && self
                    .ordinary
                    .iter()
                    .all(|a| a.valid() && !seen.contains(&profile.key(a))),
            "invalid release request or no managed tables",
        )
    }

    /// Within each root a physical address has exactly one position. Across
    /// roots only the evidence for the *same position* must agree.
    pub fn accept<'a>(
        &self,
        snapshot: &'a ReleaseSnapshot,
    ) -> Result<BTreeMap<&'a Position, &'a AppliedInput>, String> {
        self.validate()?;
        let profile = SchemaProfile::try_from(self.dialect.as_str())?;
        require(
            snapshot.version == VERSION
                && snapshot.request_id == fingerprint(self)
                && snapshot.scope == self.scope
                && !snapshot.pin.trim().is_empty()
                && snapshot.heads.len() == self.targets.len(),
            "release snapshot does not match the saved build, scope or target set",
        )?;
        require(
            snapshot
                .publications
                .windows(2)
                .all(|p| p[0].publication < p[1].publication),
            "duplicate or unordered release publications",
        )?;
        let available = snapshot
            .publications
            .iter()
            .map(|p| (&p.publication, p))
            .collect::<BTreeMap<_, _>>();
        let mut proofs = BTreeMap::new();
        let latest = self
            .targets
            .values()
            .map(|a| profile.key(a))
            .zip(snapshot.heads.iter().map(|r| &r.publication))
            .collect::<BTreeMap<_, _>>();
        for ((target, address), r) in self.targets.iter().zip(&snapshot.heads) {
            r.validate_history_evidence()?;
            require(
                r.scope == self.scope
                    && !r.plan_id.trim().is_empty()
                    && r.definition.target == *target
                    && r.publication.address == *address
                    && !r.publication.generation.trim().is_empty(),
                "mismatched release head",
            )?;
            r.definition.validate_counts(&r.counters)?;
            let ancestors = r
                .positions
                .iter()
                .chain(&r.ancestors)
                .cloned()
                .collect::<Vec<_>>();
            unique_positions(&ancestors, address)?;
            require(
                ancestors.iter().all(|p| p.version > 0),
                "incomplete release publication lineage",
            )?;
            // Only the positions in this cut participate in its reachability
            // proof. An ancestor at another version cannot fill a hole.
            let cut = std::iter::once(&r.publication)
                .chain(&ancestors)
                .filter(|p| latest.contains_key(&profile.key(&p.address)))
                .map(|p| {
                    available
                        .get(p)
                        .copied()
                        .ok_or("missing release publication")
                })
                .collect::<Result<Vec<_>, _>>()?;
            validate_publications(
                &r.publication,
                &ancestors,
                &r.definition,
                cut.iter().copied(),
                &mut proofs,
                Validation::Current,
            )?;
            let mut lineage = Lineage::new(profile);
            require(
                lineage.inputs(address, ancestors.iter()) && lineage.publications(cut.into_iter()),
                "inconsistent physical input lineage in release",
            )?;
            require(
                proofs[&r.publication].positions == r.positions
                    && proofs[&r.publication].order_independent == r.order_independent,
                "release head disagrees with its publication",
            )?;
        }
        require(
            proofs.len() == available.len(),
            "unrelated release publication",
        )?;
        validate_physical(
            profile,
            proofs.values().map(|p| &p.definition),
            self.targets.values().chain(&self.ordinary).chain(
                proofs
                    .values()
                    .flat_map(|p| p.positions.iter().map(|i| &i.address)),
            ),
        )?;
        validate_fact_owners(proofs.values().map(|p| &p.definition))?;
        for p in proofs.keys() {
            require(
                latest.get(&profile.key(&p.address)).is_some_and(|head| {
                    p.address == head.address
                        && p.generation == head.generation
                        && p.version <= head.version
                }),
                "missing or inconsistent managed release input",
            )?;
        }
        Ok(proofs)
    }
}
