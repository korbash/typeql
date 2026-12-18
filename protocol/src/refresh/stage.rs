//! Transaction-local relations shared by SQL jobs and their executor.
use super::Address;
use std::fmt::Write;

#[derive(Clone, Copy, Debug)]
pub enum Stage<'a> {
    Old,
    /// Virtual projection of the maximum revision per ID, including
    /// tombstones. Evaluated against history after each append.
    Latest(&'a Address),
    /// Legacy stage for archived pair proofs.
    PairCandidates,
    /// States from all tables of one history delivery.
    Delivery(u64),
    Candidates(Option<&'a str>),
    At(&'a Address),
    Before(&'a Address),
    Changed(&'a Address),
}

// Keep simple names readable. A literal '$' is escaped too, so no input
// can be mistaken for an escape or a separator between address parts.
fn component(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() {
            result.push(char::from(byte));
        } else {
            write!(result, "${byte:02x}").unwrap();
        }
    }
    result
}

impl Address {
    pub fn stage_suffix(&self) -> String {
        format!("{}_{}", component(&self.database), component(&self.table))
    }
}

impl Stage<'_> {
    /// An unqualified identifier. The SQL dialect supplies the schema
    /// and quotes identifiers, and the executor creates temporary objects.
    pub fn name(self) -> String {
        match self {
            Self::Latest(a) => format!("_tq_latest_{}", a.stage_suffix()),
            Self::PairCandidates => "_tq_pair_candidates".into(),
            Self::Old => "_tq_old".into(),
            Self::Delivery(batch) => format!("_tq_delivery_{batch}"),
            Self::Candidates(None) => "_tq_candidates".into(),
            Self::Candidates(Some(slot)) => format!("_tq_candidates_{}", component(slot)),
            Self::At(a) => format!("_tq_at_{}", a.stage_suffix()),
            Self::Before(a) => format!("_tq_before_{}", a.stage_suffix()),
            Self::Changed(a) => format!("_tq_changed_{}", a.stage_suffix()),
        }
    }
}

#[test]
fn address_parts_and_escapes_do_not_collide() {
    let address = |db: &str, table: &str| Address {
        database: db.into(),
        table: table.into(),
    };
    let inputs = [
        address("a", "b_c"),
        address("a_b", "c"),
        address("a", "b$5fc"),
        address("a.b", "c"),
        address("a", "b.c"),
        address("a", "b\"c"),
        address("a", "б"),
    ];
    let mut names = std::collections::BTreeSet::new();
    for input in &inputs {
        for stage in [Stage::Before(input), Stage::Changed(input)] {
            let name = stage.name();
            assert!(!name.contains('.'));
            assert!(names.insert(name.to_ascii_lowercase()));
        }
    }
    assert_eq!(
        Stage::Before(&address("dwh", "T")).name(),
        "_tq_before_dwh_T"
    );
    assert_ne!(
        Stage::Candidates(Some("a.b")).name(),
        Stage::Candidates(Some("a$2eb")).name()
    );
}
