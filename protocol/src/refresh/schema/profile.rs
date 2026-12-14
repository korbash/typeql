//! Physical name and type semantics for registered input schemas. Derive
//! these from the dialect and the original, fingerprinted DDL strings.
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaProfile {
    Sqlite,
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

enum Carrier {
    Integer,
    Real,
    Text,
    Unknown,
}

impl SchemaProfile {
    pub(super) fn identifier(self, name: &str) -> String {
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

    pub(super) fn lossless(self, declared: &str, direct: bool, target: &str) -> bool {
        match self {
            // A direct mapping still needs a statically typed Snowflake
            // column. No implicit numeric or timestamp conversion is proven.
            Self::Snowflake => Self::snowflake_type(target) == Some(declared),
            // Legacy direct layouts rely on row-level storage class checks.
            Self::Sqlite if direct => true,
            // SQLite retains native INTEGER and REAL values for Number.
            // Boolean membership and other refinements are checked per row.
            Self::Sqlite => match sqlite(declared) {
                Carrier::Integer => matches!(target, "int" | "bool" | "decimal" | "double"),
                Carrier::Real => matches!(target, "decimal" | "double"),
                Carrier::Text => matches!(target, "text" | "date" | "timestamp" | "time"),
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
        _ => Carrier::Unknown,
    }
}
