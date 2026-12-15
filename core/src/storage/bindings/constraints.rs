//! Physical scan restrictions for pinned reads and independent references.
//! A publication key identifies a contract. Several contracts can point
//! to the same scan, even with different database/table splits.
use super::{Representation, Result};
use crate::CoreError;
use typeql_protocol::refresh::SchemaProfile;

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
    Pinned(String, SchemaProfile),
    /// Only the pinned binding's own finite rows. No SQL scan is permitted.
    Catalog,
    Excluding(String, SchemaProfile),
}

impl ReadConstraint {
    pub(crate) fn pinned(rep: &Representation) -> Result<Self> {
        if matches!(rep.storage, super::Storage::Finite { .. }) {
            return Ok(Self::Catalog);
        }
        identity(rep).map(|name| Self::Pinned(name, SchemaProfile::Snowflake))
    }

    pub(crate) fn excluding(rep: &Representation) -> Result<Self> {
        // A data check without an explicit execution profile must also
        // remain independent when the consumer runs it on SQLite.
        identity(rep).map(|name| Self::Excluding(name, SchemaProfile::Sqlite))
    }

    pub(crate) fn allows(&self, rep: &Representation) -> bool {
        rep.storage
            .table()
            .is_some_and(|(database, table)| self.allows_scan(&scan(database, table)))
    }

    pub(crate) fn allows_scan(&self, name: &str) -> bool {
        match self {
            Self::Pinned(expected, profile) => profile.scan_key(expected) == profile.scan_key(name),
            Self::Catalog => false,
            Self::Excluding(denied, profile) => profile.scan_key(denied) != profile.scan_key(name),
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
        let denied = ReadConstraint::Excluding(name.clone(), SchemaProfile::Sqlite);
        let snowflake = ReadConstraint::Excluding(name.clone(), SchemaProfile::Snowflake);
        assert!(snowflake.allows_scan("WAREHOUSE.RAW.INVOICES"));
        assert!(!snowflake.allows_scan(&scan("warehouse", "raw.invoices")));
        assert!(!denied.allows_scan(&scan("warehouse", "raw.invoices")));
        assert!(!denied.allows_scan("WAREHOUSE.RAW.INVOICES"));
        assert!(denied.allows_scan("warehouse.other.invoices"));
        let pinned = ReadConstraint::Pinned(name, SchemaProfile::Snowflake);
        assert!(pinned.allows_scan("warehouse.raw.invoices"));
        assert!(matches!(
            pinned.verify_scan("warehouse.other.invoices"),
            Err(CoreError::UnavailableReference(_))
        ));
    }
}
