//! Exact names and range subscriptions share an index, with disjoint addresses.
use super::*;

const PROJECT_TAG: u8 = 3;
const CALL_OUTPUT_TAG: u8 = 5;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(untagged)]
pub enum NameNamespace {
    Public(String),
    Columns { binding: String },
}

impl Serialize for NameNamespace {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Public(name) => serializer.serialize_str(name),
            // A compact MessagePack struct would otherwise become an untagged
            // array, which cannot be decoded as the columns address.
            Self::Columns { binding } => serializer.collect_map([("binding", binding)]),
        }
    }
}

impl From<String> for NameNamespace {
    fn from(name: String) -> Self {
        Self::Public(name)
    }
}
impl From<&String> for NameNamespace {
    fn from(name: &String) -> Self {
        Self::Public(name.clone())
    }
}
impl From<&str> for NameNamespace {
    fn from(name: &str) -> Self {
        Self::Public(name.into())
    }
}

impl NameNamespace {
    pub(crate) fn address(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Public(name) => name.as_str().into(),
            Self::Columns { binding } => format!("@project/source-columns/{binding}").into(),
        }
    }

    pub(super) fn public_storage_range() -> std::ops::Range<&'static [u8]> {
        &[1, 0]..&[1, 1]
    }
    fn storage_prefix(&self) -> Vec<u8> {
        let mut key = vec![1];
        match self {
            Self::Public(namespace) => {
                key.push(0);
                push_segment(&mut key, namespace);
            }
            Self::Columns { binding } => {
                key.push(1);
                push_segment(&mut key, binding);
            }
        }
        key
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProjectName {
    Namespace(String),
    DefaultNamespace(String),
    Binding(String),
    BindingInput { binding: String, slot: String },
    ModuleReturn(String),
    CallOutput { call: String, name: String },
    Composition(CellId),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameKey {
    Object {
        namespace: NameNamespace,
        name: String,
    },
    Metric {
        namespace: NameNamespace,
        name: String,
        domain: String,
    },
    Include {
        namespace: NameNamespace,
        view: CellId,
    },
    MetricFamily {
        namespace: NameNamespace,
        name: String,
    },
    NamespaceMembers {
        namespace: NameNamespace,
    },
    FileScope(String),
    QualifiedScope,
    Diagnostic {
        module: String,
        name: String,
    },
    MetricValidation {
        module: String,
        namespace: NameNamespace,
        name: Option<String>,
    },
    Project(ProjectName),
}

impl NameKey {
    pub(crate) fn object(namespace: impl Into<NameNamespace>, name: impl Into<String>) -> Self {
        Self::Object {
            namespace: namespace.into(),
            name: name.into(),
        }
    }

    pub(crate) fn metric(
        namespace: impl Into<NameNamespace>,
        name: impl Into<String>,
        domain: String,
    ) -> Self {
        Self::Metric {
            namespace: namespace.into(),
            name: name.into(),
            domain,
        }
    }

    pub(crate) fn member(&self) -> Option<(&NameNamespace, &str)> {
        match self {
            Self::Object { namespace, name }
            | Self::Metric {
                namespace, name, ..
            }
            | Self::MetricFamily { namespace, name } => Some((namespace, name)),
            _ => None,
        }
    }

    pub(crate) fn domain(&self) -> Option<&str> {
        match self {
            Self::Metric { domain, .. } => Some(domain),
            _ => None,
        }
    }

    pub(crate) fn public_export(&self) -> bool {
        matches!(self, Self::Object { namespace: NameNamespace::Public(namespace), .. }
            | Self::Metric { namespace: NameNamespace::Public(namespace), .. } if namespace != "@sdk")
    }

    pub(crate) fn builtin(&self) -> bool {
        matches!(self, Self::Object { namespace: NameNamespace::Public(namespace), .. } if namespace == "@sdk")
    }

    pub(crate) fn call_output(&self) -> bool {
        matches!(self, Self::Project(ProjectName::CallOutput { .. }))
    }

    pub(crate) fn subscriptions(&self) -> impl Iterator<Item = Self> {
        let (members, family) = match self {
            Self::Metric {
                namespace, name, ..
            } => (
                Some(Self::NamespaceMembers {
                    namespace: namespace.clone(),
                }),
                Some(Self::MetricFamily {
                    namespace: namespace.clone(),
                    name: name.clone(),
                }),
            ),
            Self::Object { namespace, .. } | Self::Include { namespace, .. } => (
                Some(Self::NamespaceMembers {
                    namespace: namespace.clone(),
                }),
                None,
            ),
            _ => (None, None),
        };
        members.into_iter().chain(family)
    }

    pub(super) fn namespace_prefix(namespace: &NameNamespace) -> Vec<u8> {
        namespace.storage_prefix()
    }

    pub(super) fn metric_prefix(namespace: &NameNamespace, name: &str) -> Vec<u8> {
        let mut key = namespace.storage_prefix();
        key.push(1);
        push_segment(&mut key, name);
        key
    }

    pub(super) fn diagnostic_prefix(module: Option<&str>) -> Vec<u8> {
        let mut key = vec![2];
        if let Some(module) = module {
            push_segment(&mut key, module);
        }
        key
    }

    pub(super) fn call_output_prefix(call: &str) -> Vec<u8> {
        let mut key = vec![PROJECT_TAG, CALL_OUTPUT_TAG];
        push_segment(&mut key, call);
        key
    }

    pub(super) fn storage_key(&self) -> Vec<u8> {
        match self {
            Self::Object { namespace, name } => {
                let mut key = namespace.storage_prefix();
                key.push(0);
                push_segment(&mut key, name);
                key
            }
            Self::Metric {
                namespace,
                name,
                domain,
            } => {
                let mut key = Self::metric_prefix(namespace, name);
                push_segment(&mut key, domain);
                key
            }
            Self::Include { namespace, view } => {
                let mut key = namespace.storage_prefix();
                key.push(2);
                key.extend(view.0);
                key
            }
            Self::Diagnostic { module, name } => {
                let mut key = Self::diagnostic_prefix(Some(module));
                push_segment(&mut key, name);
                key
            }
            Self::Project(project) => {
                let mut key = vec![PROJECT_TAG];
                match project {
                    ProjectName::Namespace(name) => {
                        key.push(0);
                        push_segment(&mut key, name);
                    }
                    ProjectName::DefaultNamespace(path) => {
                        key.push(1);
                        push_segment(&mut key, path);
                    }
                    ProjectName::Binding(name) => {
                        key.push(2);
                        push_segment(&mut key, name);
                    }
                    ProjectName::BindingInput { binding, slot } => {
                        key.push(3);
                        push_segment(&mut key, binding);
                        push_segment(&mut key, slot);
                    }
                    ProjectName::ModuleReturn(name) => {
                        key.push(4);
                        push_segment(&mut key, name);
                    }
                    ProjectName::CallOutput { call, name } => {
                        key.push(CALL_OUTPUT_TAG);
                        push_segment(&mut key, call);
                        push_segment(&mut key, name);
                    }
                    ProjectName::Composition(domain) => {
                        key.push(6);
                        key.extend(domain.0);
                    }
                }
                key
            }
            Self::MetricValidation {
                module,
                namespace,
                name,
            } => {
                let mut key = vec![4];
                push_segment(&mut key, module);
                key.extend(namespace.storage_prefix());
                if let Some(name) = name {
                    push_segment(&mut key, name);
                }
                key
            }
            Self::FileScope(path) => {
                let mut key = vec![5];
                push_segment(&mut key, path);
                key
            }
            Self::QualifiedScope => vec![6],
            Self::MetricFamily { namespace, name } => {
                let mut key = namespace.storage_prefix();
                key[0] = 7;
                push_segment(&mut key, name);
                key
            }
            Self::NamespaceMembers { namespace } => {
                let mut key = namespace.storage_prefix();
                key[0] = 8;
                key
            }
        }
    }

    pub(super) fn read_storage_key(bytes: &[u8]) -> Result<Self> {
        let mut input = Segments(bytes);
        let key = match input.byte()? {
            1 => {
                let namespace = input.namespace()?;
                match input.byte()? {
                    0 => Self::Object {
                        namespace,
                        name: input.string()?,
                    },
                    1 => Self::Metric {
                        namespace,
                        name: input.string()?,
                        domain: input.string()?,
                    },
                    2 => Self::Include {
                        namespace,
                        view: input.cell()?,
                    },
                    _ => return Err("invalid member key".into()),
                }
            }
            2 => Self::Diagnostic {
                module: input.string()?,
                name: input.string()?,
            },
            PROJECT_TAG => Self::Project(match input.byte()? {
                0 => ProjectName::Namespace(input.string()?),
                1 => ProjectName::DefaultNamespace(input.string()?),
                2 => ProjectName::Binding(input.string()?),
                3 => ProjectName::BindingInput {
                    binding: input.string()?,
                    slot: input.string()?,
                },
                4 => ProjectName::ModuleReturn(input.string()?),
                CALL_OUTPUT_TAG => ProjectName::CallOutput {
                    call: input.string()?,
                    name: input.string()?,
                },
                6 => ProjectName::Composition(input.cell()?),
                _ => return Err("invalid project key".into()),
            }),
            4 => {
                let module = input.string()?;
                if input.byte()? != 1 {
                    return Err("invalid metric validation key".into());
                }
                let namespace = input.namespace()?;
                let name = if input.0.is_empty() {
                    None
                } else {
                    Some(input.string()?)
                };
                Self::MetricValidation {
                    module,
                    namespace,
                    name,
                }
            }
            5 => Self::FileScope(input.string()?),
            6 => Self::QualifiedScope,
            7 => Self::MetricFamily {
                namespace: input.namespace()?,
                name: input.string()?,
            },
            8 => Self::NamespaceMembers {
                namespace: input.namespace()?,
            },
            _ => return Err("invalid name key".into()),
        };
        if !input.0.is_empty() {
            return Err("trailing bytes in name key".into());
        }
        Ok(key)
    }

    pub(crate) fn address(&self) -> NameAddress {
        let (namespace, name, domain) = match self {
            Self::Object { namespace, name } => {
                (namespace.address().into_owned(), name.clone(), None)
            }
            Self::Metric {
                namespace,
                name,
                domain,
            } => (
                namespace.address().into_owned(),
                name.clone(),
                Some(domain.clone()),
            ),
            Self::Include { namespace, view } => (
                namespace.address().into_owned(),
                format!("@include/{view}"),
                None,
            ),
            Self::MetricFamily { namespace, name } => (
                namespace.address().into_owned(),
                name.clone(),
                Some("*".into()),
            ),
            Self::NamespaceMembers { namespace } => {
                (namespace.address().into_owned(), "*".into(), None)
            }
            Self::FileScope(path) => ("@project/file-scopes".into(), path.clone(), None),
            Self::QualifiedScope => (
                "@project/file-scopes".into(),
                "@project/qualified-binding".into(),
                None,
            ),
            Self::Diagnostic { module, name } => (format!("@error/{module}"), name.clone(), None),
            Self::MetricValidation {
                module,
                namespace,
                name,
            } => (
                format!("@metric-validation/{module}"),
                format!("{}.{}", namespace.address(), name.as_deref().unwrap_or("*")),
                None,
            ),
            Self::Project(project) => match project {
                ProjectName::Namespace(name) => ("@project.namespaces".into(), name.clone(), None),
                ProjectName::DefaultNamespace(path) => {
                    ("@project/default-namespaces".into(), path.clone(), None)
                }
                ProjectName::Binding(name) => ("@project/bindings".into(), name.clone(), None),
                ProjectName::BindingInput { binding, slot } => (
                    format!("@project/binding-inputs/{binding}"),
                    slot.clone(),
                    None,
                ),
                ProjectName::ModuleReturn(name) => {
                    ("@project/module-returns".into(), name.clone(), None)
                }
                ProjectName::CallOutput { call, name } => {
                    (format!("@project/calls/{call}"), name.clone(), None)
                }
                ProjectName::Composition(domain) => (domain.to_string(), "*".into(), None),
            },
        };
        NameAddress {
            namespace,
            name,
            domain,
        }
    }
}

/// Existing Lua and inspection packets carry flat addresses. Range users and
/// project rows use their canonical typed address in binary storage.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NameAddress {
    pub namespace: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

impl NameAddress {
    pub(crate) fn key(self) -> NameKey {
        // Module returns are passed through Lua as opaque symbolic addresses.
        if self.namespace == "@project/module-returns" {
            return NameKey::Project(ProjectName::ModuleReturn(self.name));
        }
        match self.domain {
            Some(domain) => NameKey::metric(self.namespace, self.name, domain),
            None => NameKey::object(self.namespace, self.name),
        }
    }
}

impl std::fmt::Display for NameKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let address = self.address();
        write!(f, "{}.{}", address.namespace, address.name)
    }
}

impl Serialize for NameKey {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            self.address().serialize(serializer)
        } else {
            serializer.serialize_bytes(&self.storage_key())
        }
    }
}

impl<'de> Deserialize<'de> for NameKey {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = NameKey;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a name address map or typed name address bytes")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<NameKey, A::Error> {
                NameAddress::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(NameAddress::key)
            }

            fn visit_bytes<E: serde::de::Error>(
                self,
                value: &[u8],
            ) -> std::result::Result<NameKey, E> {
                NameKey::read_storage_key(value).map_err(E::custom)
            }
        }
        // Serde buffers internally tagged enum fields. The resulting
        // deserializer does not retain the outer codec's human-readable flag.
        deserializer.deserialize_any(Visitor)
    }
}

fn push_segment(key: &mut Vec<u8>, value: &str) {
    key.extend((value.len() as u64).to_be_bytes());
    key.extend(value.as_bytes());
}

struct Segments<'a>(&'a [u8]);

impl<'a> Segments<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (segment, remainder) = self.0.split_at_checked(count).ok_or("truncated name key")?;
        self.0 = remainder;
        Ok(segment)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn string(&mut self) -> Result<String> {
        let length = u64::from_be_bytes(self.take(8)?.try_into().unwrap());
        let length = usize::try_from(length).map_err(|_| "name key exceeds address space")?;
        Ok(std::str::from_utf8(self.take(length)?)
            .map_err(|_| "invalid name key text")?
            .into())
    }
    fn cell(&mut self) -> Result<CellId> {
        Ok(CellId(self.take(32)?.try_into().unwrap()))
    }
    fn namespace(&mut self) -> Result<NameNamespace> {
        match self.byte()? {
            0 => Ok(NameNamespace::Public(self.string()?)),
            1 => Ok(NameNamespace::Columns {
                binding: self.string()?,
            }),
            _ => Err("invalid name namespace".into()),
        }
    }
}

#[cfg(test)]
impl NameKey {
    pub(crate) fn fixture(namespace: &str, name: &str) -> Self {
        if let Some(module) = namespace.strip_prefix("@error/") {
            return Self::Diagnostic {
                module: module.into(),
                name: name.into(),
            };
        }
        match namespace {
            "@project/file-scopes" => return Self::FileScope(name.into()),
            "@project/bindings" => return Self::Project(ProjectName::Binding(name.into())),
            _ => {}
        }
        match name.split_once('\0') {
            Some((name, domain)) => Self::metric(namespace, name, domain.into()),
            None => Self::object(namespace, name),
        }
    }

    pub(crate) fn fixture_name(&self) -> String {
        let address = self.address();
        match address.domain {
            Some(domain) => format!("{}\0{domain}", address.name),
            None => address.name,
        }
    }
}
