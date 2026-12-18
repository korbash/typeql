//! Physical name and type semantics for registered input schemas. Derive
//! these from the dialect and the original, fingerprinted DDL strings.
use crate::refresh::{Address, Stage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, Hash, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaProfile {
    Sqlite,
    #[default]
    Snowflake,
}

impl TryFrom<&str> for SchemaProfile {
    type Error = String;

    fn try_from(dialect: &str) -> Result<Self, Self::Error> {
        match dialect {
            "sqlite" => Ok(Self::Sqlite),
            "snowflake" => Ok(Self::Snowflake),
            _ => Err(format!(
                "unsupported input schema profile for dialect {dialect}"
            )),
        }
    }
}

pub const BATCHES_SUFFIX: &str = "__typeql_batches";

impl Address {
    /// Reserved for older deployments and sealed plans. New writers
    /// neither provision this address nor consult its contents.
    pub fn key_image(&self) -> Self {
        Self {
            database: self.database.clone(),
            table: format!("{}__typeql_keys", self.table),
        }
    }
    pub fn batches(&self) -> Self {
        Self {
            database: self.database.clone(),
            table: format!("{}{BATCHES_SUFFIX}", self.table),
        }
    }

    pub fn scan(&self) -> String {
        format!("{}.{}", self.database, self.table)
    }
}

#[derive(PartialEq, Eq)]
enum Carrier {
    Integer,
    Real,
    Text,
    Json,
    Unknown,
}

impl SchemaProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Snowflake => "snowflake",
        }
    }

    /// The SQL printer quotes each dot-separated component of the joined
    /// path. Keep the two original fields on the wire and in fingerprints.
    pub fn key(self, address: &Address) -> String {
        self.scan_key(&address.scan())
    }

    pub fn scan_key(self, path: &str) -> String {
        self.identifier(path)
    }

    /// Only the executor knows which database a two-part Snowflake name
    /// resolves to. It must check for aliases again with that context.
    pub fn resolved_key(self, address: &Address, current_database: &str) -> String {
        let path = self.key(address);
        if self == Self::Snowflake && path.split('.').count() == 2 {
            format!("{current_database}.{path}")
        } else {
            path
        }
    }

    /// A history's registry is part of that publication. Even an ordinary
    /// table cannot claim its address, including under another path split.
    pub fn check_batch_addresses<'a>(
        self,
        histories: impl IntoIterator<Item = &'a Address>,
        scans: impl IntoIterator<Item = &'a Address>,
    ) -> Result<(), String> {
        let reserved = histories
            .into_iter()
            .flat_map(|owner| [self.key(&owner.batches()), self.key(&owner.key_image())])
            .collect::<BTreeSet<_>>();
        if !reserved.is_empty() {
            for scan in scans {
                if reserved.contains(&self.key(scan)) {
                    return Err(format!("reserved history batch registry {}", scan.scan()));
                }
            }
        }
        Ok(())
    }

    /// Only Snowflake can turn distinct two- and three-part paths into
    /// aliases. Include all writers, their service tables and raw inputs,
    /// even when the current calculation does not need to read them.
    pub fn publication_aliases<'a>(
        self,
        writers: impl IntoIterator<Item = &'a Address>,
        histories: &[&Address],
        scans: &[&Address],
    ) -> Result<Vec<(Address, Address)>, String> {
        self.check_batch_addresses(histories.iter().copied(), scans.iter().copied())?;
        if self != Self::Snowflake {
            return Ok(vec![]);
        }

        let mut paths = BTreeMap::new();
        for &address in scans {
            paths.entry(self.key(address)).or_insert((address, false));
        }
        let mut services = Vec::new();
        for address in writers {
            paths.insert(self.key(address), (address, true));
            services.push(Address {
                database: address.database.clone(),
                table: format!("{}_CHANGES", address.table),
            });
        }
        services.extend(
            histories
                .iter()
                .flat_map(|owner| [owner.batches(), owner.key_image()]),
        );
        for service in &services {
            if paths.insert(self.key(service), (service, true)).is_some() {
                return Err(format!("reserved publication table {}", service.scan()));
            }
        }

        let mut aliases = Vec::new();
        for (path, &(qualified, owner)) in &paths {
            if path.split('.').count() != 3 {
                continue;
            }
            if let Some((_, short)) = path.split_once('.') {
                if let Some(&(unqualified, other_owner)) = paths.get(short) {
                    if owner || other_owner {
                        aliases.push((unqualified.clone(), qualified.clone()));
                    }
                }
            }
        }
        Ok(aliases)
    }

    pub fn stage(self, stage: Stage<'_>) -> String {
        match self {
            Self::Snowflake => stage.name(),
            Self::Sqlite => format!("temp.{}", stage.name()),
        }
    }

    pub fn identifier(self, name: &str) -> String {
        match self {
            Self::Sqlite => name.to_ascii_lowercase(),
            // The SQL printer quotes each physical identifier verbatim.
            Self::Snowflake => name.to_owned(),
        }
    }

    /// Canonical SDK carriers for a Snowflake delivery. The executor supplies
    /// normalized metadata, never arbitrary type expressions or DDL aliases.
    pub fn snowflake_type(slot: &str) -> Option<&'static str> {
        Some(match slot {
            "bool" => "BOOLEAN",
            "int" => "NUMBER(38,0)",
            "decimal" => "DECFLOAT",
            "double" => "DOUBLE",
            "text" => "VARCHAR",
            "date" => "DATE",
            "timestamp" => "TIMESTAMP_TZ",
            "time" => "TIME",
            "variant" => "VARIANT",
            _ => return None,
        })
    }

    pub(super) fn same_carrier(self, left: &str, right: &str) -> bool {
        match self {
            Self::Snowflake => left == right,
            Self::Sqlite => sqlite(left) == sqlite(right),
        }
    }

    pub(super) fn lossless(self, declared: &str, target: &str) -> bool {
        match self {
            Self::Snowflake => Self::snowflake_type(target) == Some(declared),
            // SQLite retains native INTEGER and REAL values for Number.
            // Boolean membership and other refinements are checked per row.
            Self::Sqlite => match sqlite(declared) {
                Carrier::Integer => matches!(target, "int" | "bool" | "decimal" | "double"),
                Carrier::Real => matches!(target, "decimal" | "double"),
                Carrier::Text => matches!(target, "text" | "date" | "timestamp" | "time" | "variant"),
                Carrier::Json => target == "variant",
                Carrier::Unknown => false,
            },
        }
    }
}

fn sqlite(declared: &str) -> Carrier {
    let ty = declared.trim().to_ascii_uppercase();
    // Restrict optional widths to decimal digits. A quoted SQLite type
    // such as "TEXT(INT)" has INTEGER affinity despite its prefix.
    let base = match ty.split_once('(') {
        Some((name, width))
            if width.strip_suffix(')').is_some_and(|n| {
                !n.trim().is_empty() && n.trim().bytes().all(|b| b.is_ascii_digit())
            }) =>
        {
            name.trim_end()
        }
        Some(_) => return Carrier::Unknown,
        None => ty.as_str(),
    };
    match base {
        "INTEGER" | "INT" | "TINYINT" | "SMALLINT" | "MEDIUMINT" | "BIGINT" | "INT2" | "INT8"
        | "UNSIGNED BIG INT" => Carrier::Integer,
        "REAL" | "DOUBLE" | "DOUBLE PRECISION" | "FLOAT" => Carrier::Real,
        "TEXT" | "CHAR" | "CHARACTER" | "VARCHAR" | "VARYING CHARACTER" | "NCHAR"
        | "NATIVE CHARACTER" | "NVARCHAR" | "CLOB" => Carrier::Text,
        "JSON" if base == ty => Carrier::Json,
        _ => Carrier::Unknown,
    }
}
