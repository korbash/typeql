//! Exact names and range subscriptions share an index, with disjoint addresses.
use super::*;

pub(crate) const SDK_NAMESPACE: &str = "@sdk";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(transparent)]
pub struct NameNamespace(pub(crate) String);

impl From<String> for NameNamespace {
    fn from(name: String) -> Self {
        Self(name)
    }
}
impl From<&String> for NameNamespace {
    fn from(name: &String) -> Self {
        Self(name.clone())
    }
}
impl From<&str> for NameNamespace {
    fn from(name: &str) -> Self {
        Self(name.into())
    }
}

impl NameNamespace {
    pub(crate) fn check_publication(name: &str) -> Result<()> {
        if name == SDK_NAMESPACE {
            return Err(crate::error::SemanticError::new(
                crate::error::SemanticErrorKind::General,
                format!("namespace {SDK_NAMESPACE} is reserved for the SDK"),
            )
            .into());
        }
        Ok(())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn diagnostic(&self) -> String {
        let name = &self.0;
        if let Some(encoded) = name.strip_prefix("file-named:") {
            if let Ok([_, suffix]) = serde_json::from_str::<[String; 2]>(encoded) {
                return format!("file namespace {suffix:?}");
            }
        }
        if name.starts_with("file:") {
            "file namespace".into()
        } else {
            name.clone()
        }
    }

    fn storage_prefix(&self) -> Vec<u8> {
        let mut key = vec![1];
        key.push(0);
        push_segment(&mut key, &self.0);
        key
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ProjectName {
    Namespace(String),
    DefaultNamespace(String),
    Binding(String),
    /// One writer for a physical table, independently of read aliases.
    Writer(String),
    /// A locally checked candidate, indexed by scan so changes to a
    /// different physical table never invalidate this writer.
    WriterCandidate {
        address: String,
        publication: String,
    },
    /// One changes input owns first arrivals across all filters of a root.
    ArrivalOwner(CellId),
    ArrivalCandidate {
        root: CellId,
        publication: String,
    },
    BindingInput {
        binding: String,
        slot: String,
    },
    Recovery {
        source: String,
        binding: String,
    },
    RecoverySource(String),
    ModuleReturn(String),
    CallOutput {
        call: String,
        name: String,
    },
    LocalDimension {
        path: String,
        reference: String,
    },
    Composition(CellId),
    /// A publication of a public key that another module holds. It waits on
    /// that key through `names.users` and takes it once the key is free.
    Parked {
        module: String,
        key: Box<NameKey>,
    },
    /// A navigation root for a built dot read. Several calls can execute the
    /// same source token under one owner and produce different cells.
    MemberRead {
        module: String,
        path: String,
        field: usize,
        cell: CellId,
        /// None records a non-member execution of this token. An empty path
        /// points directly at the read. A case owns paths into its arms.
        member_path: Option<MemberPath>,
    },
    /// Range subscription to declarations on one exact branch domain.
    BranchFields(CellId),
    /// Family declarations are independent of public object aliases.
    Family(String),
    FamilyObjects(String),
    /// An expression used as a decoder field type can itself read names.
    FamilyFieldType {
        module: String,
        family: String,
        field: String,
        versions: Vec<i64>,
    },
    /// Subscription to possible sources of direct references, even if empty.
    Families,
    /// The one local key declaration, shared by every alias and namespace.
    BaseKey(CellId),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum NameKey {
    Object {
        namespace: NameNamespace,
        name: String,
    },
    Metric {
        namespace: NameNamespace,
        name: String,
        domain: CellId,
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
    /// Root of one view check. Repeating an identical view shares its cell
    /// but keeps each creation site. Never an input to a formula.
    ViewValidation {
        module: String,
        call: Option<String>,
        occurrence: u64,
    },
    Project(ProjectName),
    /// Selector of the objects and includes of a namespace without its metrics:
    /// a read of one metric name loads only that family besides them.
    NamespaceIncludes {
        namespace: NameNamespace,
    },
    /// Keep an unused local check live for recomputation. Different sites
    /// can own the same structural check, and one site can run in a factory.
    LocalValidation {
        module: String,
        site: DeclarationLocation,
        check: CellId,
    },
}

impl NameKey {
    pub(crate) fn base_key(root: &crate::semantic_plan::identity::NominalDeclKey) -> Result<Self> {
        Ok(Self::Project(ProjectName::BaseKey(root.root_domain_key()?)))
    }

    pub(crate) fn object(namespace: impl Into<NameNamespace>, name: impl Into<String>) -> Self {
        Self::Object {
            namespace: namespace.into(),
            name: name.into(),
        }
    }

    pub(crate) fn metric(
        namespace: impl Into<NameNamespace>,
        name: impl Into<String>,
        domain: CellId,
    ) -> Self {
        Self::Metric {
            namespace: namespace.into(),
            name: name.into(),
            domain,
        }
    }

    pub(crate) fn diagnostic(&self) -> String {
        match self.member() {
            Some((namespace, name)) => format!("{}.{name}", namespace.diagnostic()),
            None => self.to_string(),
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

    pub(crate) fn domain(&self) -> Option<&CellId> {
        match self {
            Self::Metric { domain, .. } => Some(domain),
            _ => None,
        }
    }

    pub(crate) fn public_export(&self) -> bool {
        matches!(self, Self::Object { namespace: NameNamespace(namespace), .. }
            | Self::Metric { namespace: NameNamespace(namespace), .. } if namespace != SDK_NAMESPACE)
    }

    /// Private key declarations share the duplicate and memo rules of a
    /// public declaration, without becoming namespace or navigation entries.
    pub(crate) fn single_publication(&self) -> bool {
        self.registered_publication() || matches!(self, Self::Project(ProjectName::BaseKey(_)))
    }

    pub(super) fn registered_publication(&self) -> bool {
        self.public_export() || matches!(
            self, Self::Project(ProjectName::Family(_) | ProjectName::FamilyObjects(_))
        )
    }

    pub(crate) fn builtin(&self) -> bool {
        matches!(self, Self::Object { namespace: NameNamespace(namespace), .. } if namespace == SDK_NAMESPACE)
    }

    pub(super) fn publication_namespace(&self) -> Option<&str> {
        match self {
            Self::Object { namespace, .. }
            | Self::Metric { namespace, .. }
            | Self::Include { namespace, .. } => Some(namespace.as_str()),
            _ => None,
        }
    }

    pub(crate) fn call_output(&self) -> bool {
        matches!(self, Self::Project(ProjectName::CallOutput { .. }))
    }

    /// An exact metric is available only if its family registered.
    pub(crate) fn registration_group(&self) -> Option<Self> {
        let Self::Metric { namespace, name, .. } = self else { return None };
        Some(Self::MetricFamily { namespace: namespace.clone(), name: name.clone() })
    }

    pub(crate) fn subscriptions(&self) -> impl Iterator<Item = Self> {
        // A parked claim changes availability even if the primary row and
        // its type stay the same. Include exact and range subscriptions.
        let exact = match self {
            Self::Project(ProjectName::Parked { key, .. }) if key.registered_publication() => Some(&**key),
            _ => None,
        };
        let key = exact.unwrap_or(self);
        let (members, family) = match key {
            Self::MetricValidation { namespace, name: Some(name), .. } |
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
            Self::Include { namespace, .. } => (
                Some(Self::NamespaceMembers {
                    namespace: namespace.clone(),
                }),
                Some(Self::NamespaceIncludes {
                    namespace: namespace.clone(),
                }),
            ),
            Self::Object { namespace, .. } => (
                Some(Self::NamespaceMembers {
                    namespace: namespace.clone(),
                }),
                None,
            ),
            Self::Project(ProjectName::Recovery { source, .. }) => (
                Some(Self::Project(ProjectName::RecoverySource(source.clone()))),
                None,
            ),
            Self::Project(ProjectName::WriterCandidate { address, .. }) => (
                Some(Self::Project(ProjectName::Writer(address.clone()))),
                None,
            ),
            Self::Project(ProjectName::ArrivalCandidate { root, .. }) => {
                (Some(Self::Project(ProjectName::ArrivalOwner(*root))), None)
            }
            Self::Project(ProjectName::Family(name)) => (
                Some(Self::Project(ProjectName::Families)),
                Some(Self::Project(ProjectName::FamilyObjects(name.clone()))),
            ),
            Self::Project(ProjectName::FamilyObjects(_)) => (
                Some(Self::Project(ProjectName::Families)), None,
            ),
            _ => (None, None),
        };
        let fields = key
            .domain()
            .copied()
            .map(|domain| Self::Project(ProjectName::BranchFields(domain)));
        exact.cloned().into_iter().chain(members).chain(family).chain(fields)
    }

    pub(super) fn competing_claims(&self) -> Vec<u8> {
        let mut prefix = vec![12];
        if let Some((namespace, name)) = self.member() {
            prefix.push(0);
            push_segment(&mut prefix, namespace.as_str());
            prefix.push(u8::from(self.domain().is_some()));
            push_segment(&mut prefix, name);
        } else if let Self::Project(ProjectName::Family(label) | ProjectName::FamilyObjects(label)) = self {
            // Both descriptors consume the registration verdict of H.
            prefix.push(1);
            push_segment(&mut prefix, label);
        }
        prefix
    }

    pub(super) fn namespace_prefix(namespace: &NameNamespace) -> Vec<u8> {
        namespace.storage_prefix()
    }

    pub(super) fn include_prefix(namespace: &NameNamespace) -> Vec<u8> {
        let mut key = namespace.storage_prefix();
        key.push(2);
        key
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

    pub(super) fn local_dimension_prefix(path: &str) -> Vec<u8> {
        let mut key = vec![5];
        push_segment(&mut key, path);
        key
    }

    pub(in crate::storage) const BINDING_PREFIX: &'static [u8] = &[8];
    pub(super) const FAMILY_PREFIX: &'static [u8] = &[11];

    pub(super) fn writer_prefix(address: &str) -> Vec<u8> {
        let mut key = vec![9];
        push_segment(&mut key, address);
        key
    }

    pub(super) fn arrival_prefix(root: &CellId) -> Vec<u8> {
        let mut key = vec![10];
        key.extend(root.0);
        key
    }

    pub(super) fn recovery_prefix(source: &str) -> Vec<u8> {
        let mut key = vec![7];
        push_segment(&mut key, source);
        key
    }

    pub(super) fn call_output_prefix(call: &str) -> Vec<u8> {
        let mut key = vec![3];
        push_segment(&mut key, call);
        key
    }

    // redb range scans order the namespace, metric family, diagnostics and
    // call output groups by prefix. The suffix is the ordinary serde address.
    pub(super) fn ordered_prefix(&self) -> Vec<u8> {
        match self {
            Self::Object { namespace, .. } => {
                let mut key = namespace.storage_prefix();
                key.push(0);
                key
            }
            Self::Include { namespace, .. } => Self::include_prefix(namespace),
            Self::Metric {
                namespace, name, ..
            } => Self::metric_prefix(namespace, name),
            Self::Diagnostic { module, .. } => Self::diagnostic_prefix(Some(module)),
            Self::Project(ProjectName::CallOutput { call, .. }) => Self::call_output_prefix(call),
            Self::Project(ProjectName::LocalDimension { path, .. }) => {
                Self::local_dimension_prefix(path)
            }
            Self::Project(ProjectName::Recovery { source, .. }) => Self::recovery_prefix(source),
            Self::Project(ProjectName::Binding(_)) => Self::BINDING_PREFIX.to_vec(),
            Self::Project(ProjectName::Family(_)) => Self::FAMILY_PREFIX.to_vec(),
            Self::Project(ProjectName::WriterCandidate { address, .. }) => Self::writer_prefix(address),
            Self::Project(ProjectName::ArrivalCandidate { root, .. }) => Self::arrival_prefix(root),
            Self::FileScope(_) => vec![0],
            _ => vec![4],
        }
    }

    pub(super) fn storage_key(&self) -> Result<Vec<u8>> {
        let mut key = self.ordered_prefix();
        let offset = key.len() as u64;
        key.extend(encode(self)?);
        key.extend(offset.to_be_bytes());
        Ok(key)
    }

    pub(super) fn read_storage_key(bytes: &[u8]) -> Result<Self> {
        let (data, offset) = bytes
            .split_last_chunk::<8>()
            .ok_or("missing name key offset")?;
        let offset =
            usize::try_from(u64::from_be_bytes(*offset)).map_err(|_| "invalid name key offset")?;
        decode(data.get(offset..).ok_or("invalid name key offset")?)
    }
}

impl std::fmt::Display for NameNamespace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for NameKey {
    // Messages name keys in TypeQL terms, never in Rust Debug form.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Object { namespace, name }
            | Self::Metric {
                namespace, name, ..
            }
            | Self::MetricFamily { namespace, name } => write!(f, "{namespace}.{name}"),
            Self::Include { namespace, .. } => write!(f, "include into namespace {namespace}"),
            Self::NamespaceMembers { namespace } => write!(f, "namespace {namespace}"),
            Self::NamespaceIncludes { namespace } => write!(f, "includes of namespace {namespace}"),
            Self::FileScope(path) => write!(f, "tq.use scope of {path}"),
            Self::QualifiedScope => write!(f, "qualified namespace view"),
            Self::Diagnostic { module, .. } => write!(f, "diagnostic of module {module}"),
            Self::LocalValidation { module, .. } => write!(f, "local check in {module}"),
            Self::MetricValidation {
                namespace, name, ..
            } => match name {
                Some(name) => write!(f, "validation of {namespace}.{name}"),
                None => write!(f, "validation of namespace {namespace}"),
            },
            Self::ViewValidation { module, .. } => write!(f, "namespace view check in {module}"),
            Self::Project(name) => match name {
                ProjectName::Binding(binding) | ProjectName::Recovery { binding, .. } => {
                    write!(f, "binding {binding}")
                }
                ProjectName::Namespace(namespace) => write!(f, "namespace {namespace}"),
                ProjectName::Writer(address) => write!(f, "writer for {address}"),
                ProjectName::WriterCandidate { address, publication } => {
                    write!(f, "{publication} writing {address}")
                }
                ProjectName::ArrivalOwner(root) => write!(f, "history owner for {root}"),
                ProjectName::ArrivalCandidate { root, publication } => {
                    write!(f, "{publication} providing history for {root}")
                }
                ProjectName::DefaultNamespace(path) => write!(f, "default namespace of {path}"),
                ProjectName::BindingInput { binding, slot } => {
                    write!(f, "input {slot} of binding {binding}")
                }
                ProjectName::RecoverySource(source) => {
                    write!(f, "recoveries over binding {source}")
                }
                ProjectName::ModuleReturn(module) => write!(f, "return value of module {module}"),
                ProjectName::CallOutput { call, name } => write!(f, "output {name} of call {call}"),
                ProjectName::LocalDimension { path, .. } => write!(f, "local dimension in {path}"),
                ProjectName::MemberRead { path, .. } => write!(f, "member read in {path}"),
                ProjectName::Composition(cell) => write!(f, "composition {cell}"),
                ProjectName::BranchFields(_) => write!(f, "history branch properties"),
                ProjectName::Family(name) => write!(f, "family {name}"),
                ProjectName::FamilyObjects(name) => write!(f, "objects of {name}"),
                ProjectName::FamilyFieldType { family, field, .. } => write!(f, "type of {family}.{field}"),
                ProjectName::Families => write!(f, "history families"),
                ProjectName::BaseKey(_) => write!(f, "local key for the same root"),
                ProjectName::Parked { module, key } => {
                    write!(f, "{key} published by module {module}")
                }
            },
        }
    }
}

fn push_segment(key: &mut Vec<u8>, value: &str) {
    key.extend((value.len() as u64).to_be_bytes());
    key.extend(value.as_bytes());
}

#[cfg(test)]
impl NameKey {
    pub(crate) fn fixture(namespace: &str, name: &str) -> Self {
        match name.split_once('\0') {
            Some((name, domain)) => Self::metric(
                namespace,
                name,
                domain.parse().unwrap_or_else(|_| CellId::fixture(domain)),
            ),
            None => Self::object(namespace, name),
        }
    }

    pub(crate) fn fixture_name(&self) -> String {
        match self {
            Self::Metric { name, domain, .. } => format!("{name}\0{domain}"),
            Self::Object { name, .. } => name.clone(),
            _ => self.to_string(),
        }
    }
}
