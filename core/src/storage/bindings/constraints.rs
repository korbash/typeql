//! Physical scan restrictions for pinned reads and independent references.
//! A publication key identifies a contract. Several contracts can point
//! to the same scan, even with different database/table splits.
use super::{Representation, Result};
use crate::CoreError;

pub(crate) fn scan(database: &str, table: &str) -> String {
    format!("{database}.{table}")
}

pub(crate) fn identity(rep: &Representation) -> Result<String> {
    let (database, table) = rep.storage.table().ok_or_else(|| {
        CoreError::UnavailableReference(
            "для независимой проверки требуется физическая таблица".into(),
        )
    })?;
    Ok(scan(database, table))
}

#[derive(Clone, Debug)]
pub(crate) enum ReadConstraint {
    Pinned(String),
    /// Only the pinned binding's own finite rows. No SQL scan is permitted.
    Catalog,
    Excluding(String),
}

impl ReadConstraint {
    pub(crate) fn pinned(rep: &Representation) -> Result<Self> {
        if matches!(rep.storage, super::Storage::Finite { .. }) {
            return Ok(Self::Catalog);
        }
        identity(rep).map(Self::Pinned)
    }

    pub(crate) fn excluding(rep: &Representation) -> Result<Self> {
        identity(rep).map(Self::Excluding)
    }

    pub(crate) fn allows(&self, rep: &Representation) -> bool {
        rep.storage
            .table()
            .is_some_and(|(database, table)| self.allows_scan(&scan(database, table)))
    }

    pub(crate) fn allows_scan(&self, name: &str) -> bool {
        match self {
            Self::Pinned(expected) => expected == name,
            Self::Catalog => false,
            // A consumer may resolve case variants to the same object. Be
            // conservative here even though SQL quotes every component.
            Self::Excluding(denied) => !denied.eq_ignore_ascii_case(name),
        }
    }

    pub(crate) fn verify_scan(&self, name: &str) -> Result<()> {
        if self.allows_scan(name) {
            return Ok(());
        }
        Err(CoreError::UnavailableReference(format!(
            "проверка требует недопустимое чтение {name}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_follows_the_scan_not_the_publication_or_component_split() {
        let name = scan("warehouse.raw", "invoices");
        let denied = ReadConstraint::Excluding(name.clone());
        assert!(!denied.allows_scan(&scan("warehouse", "raw.invoices")));
        assert!(!denied.allows_scan("WAREHOUSE.RAW.INVOICES"));
        assert!(denied.allows_scan("warehouse.other.invoices"));
        let pinned = ReadConstraint::Pinned(name);
        assert!(pinned.allows_scan("warehouse.raw.invoices"));
        assert!(matches!(
            pinned.verify_scan("warehouse.other.invoices"),
            Err(CoreError::UnavailableReference(_))
        ));
    }
}
