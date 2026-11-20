//! Physical scalar carriers. Names are used at SQL and presentation boundaries.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Deserialize,
    serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    #[default]
    #[serde(rename = "")]
    Unknown,
    Any,
    Variant,
    Null,
    Boolean,
    Number,
    String,
    Date,
    DateTime,
    Time,
    Record,
    Pair,
}

impl StorageKind {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        [
            Self::Any,
            Self::Null,
            Self::Boolean,
            Self::Number,
            Self::String,
            Self::Date,
            Self::DateTime,
            Self::Time,
            Self::Record,
            Self::Pair,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == name)
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Any => "any",
            Self::Variant => "variant",
            Self::Null => "null",
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::String => "string",
            Self::Date => "date",
            Self::DateTime => "datetime",
            Self::Time => "time",
            Self::Record => "record",
            Self::Pair => "pair",
        }
    }
}

impl std::fmt::Display for StorageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
