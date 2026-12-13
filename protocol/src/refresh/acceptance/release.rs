//! One immutable database snapshot, including the actual recipe of each
//! published result. No batches, SQL or jobs are requested by this operation.
use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRequest {
    pub version: u32,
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
    pub heads: Vec<ReleaseHead>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseHead {
    pub receipt: RefreshReceipt,
    /// As for a managed input at discovery, including the root publication.
    pub publications: Vec<AppliedInput>,
}

impl ReleaseRequest {
    pub fn validate(&self) -> Result<(), String> {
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
                    !name.is_empty() && address.valid() && seen.insert(address)
                })
                && self.ordinary.iter().all(|a| a.valid() && !seen.contains(a)),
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
        require(
            snapshot.version == VERSION
                && snapshot.request_id == fingerprint(self)
                && snapshot.scope == self.scope
                && !snapshot.pin.trim().is_empty()
                && snapshot.heads.len() == self.targets.len(),
            "release snapshot does not match the saved build, scope or target set",
        )?;
        let mut proofs = BTreeMap::new();
        let latest = self
            .targets
            .values()
            .zip(snapshot.heads.iter().map(|h| &h.receipt.publication))
            .collect::<BTreeMap<_, _>>();
        for ((target, address), head) in self.targets.iter().zip(&snapshot.heads) {
            let r = &head.receipt;
            require(
                r.version == VERSION
                    && r.scope == self.scope
                    && !r.plan_id.trim().is_empty()
                    && r.definition.target == *target
                    && r.publication.address == *address
                    && !r.publication.generation.trim().is_empty(),
                "mismatched release head",
            )?;
            r.counters.validate()?;
            let ancestors = r
                .positions
                .iter()
                .chain(&r.ancestors)
                .cloned()
                .collect::<Vec<_>>();
            unique_positions(&ancestors, address)?;
            // Evidence in a different root cannot fill a hole in this cut.
            let managed = ancestors
                .iter()
                .filter(|p| latest.contains_key(&p.address))
                .count();
            require(
                head.publications.len() == managed + 1 && ancestors.iter().all(|p| p.version > 0),
                "incomplete release publication lineage",
            )?;
            validate_publications(
                &r.publication,
                &ancestors,
                &r.definition,
                &head.publications,
                &mut proofs,
            )?;
            require(
                proofs[&r.publication].positions == r.positions,
                "release head disagrees with its publication",
            )?;
        }
        for p in proofs.keys() {
            require(
                latest.get(&p.address).is_some_and(|head| {
                    p.generation == head.generation && p.version <= head.version
                }),
                "missing or inconsistent managed release input",
            )?;
        }
        Ok(proofs)
    }
}
