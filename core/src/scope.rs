//! One file scope contains executed namespace views. Source positions and Lua
//! locals are never resolution inputs; Scopes retain the current scope cell.
use crate::storage::{CellNameKey, NameNamespace};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    #[serde(default)]
    pub only: Option<BTreeSet<String>>,
    #[serde(default)]
    pub hide: BTreeSet<String>,
    #[serde(default)]
    pub rename: BTreeMap<String, String>,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
}
impl View {
    fn originals(&self, visible: &str) -> BTreeSet<String> {
        let renamed = vec![visible];
        let mut names = BTreeSet::new();
        for name in renamed {
            if let Some(name) = name
                .strip_prefix(&self.prefix)
                .and_then(|name| name.strip_suffix(&self.suffix))
            {
                if !self.rename.contains_key(name) {
                    names.insert(name.to_owned());
                }
                names.extend(
                    self.rename
                        .iter()
                        .filter(|(_, target)| target.as_str() == name)
                        .map(|(original, _)| original.clone()),
                );
            }
        }
        names.retain(|name| self.name(name).as_deref() == Some(visible));
        names
    }
    pub(crate) fn name(&self, original: &str) -> Option<String> {
        if self
            .only
            .as_ref()
            .is_some_and(|only| !only.contains(original))
            || self.hide.contains(original)
        {
            return None;
        }
        let name = self
            .rename
            .get(original)
            .map(String::as_str)
            .unwrap_or(original);
        let name = format!("{}{}{}", self.prefix, name, self.suffix);
        Some(name)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub namespace: NameNamespace,
    #[serde(default)]
    pub views: Vec<View>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileScope {
    pub imports: Vec<Import>,
}
impl FileScope {
    pub(crate) fn canonicalize(&mut self) {
        self.imports.sort_by_cached_key(|import| {
            crate::storage::canonical_key(import).expect("serializable scope import")
        });
        self.imports.dedup();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn views_are_explicit_and_scope_order_is_not_priority() {
        let mut scope = FileScope {
            imports: vec![
                Import {
                    namespace: "z".into(),
                    views: vec![],
                },
                Import {
                    namespace: "a".into(),
                    views: vec![],
                },
            ],
        };
        let reverse = FileScope {
            imports: scope.imports.iter().rev().cloned().collect(),
        };
        scope.canonicalize();
        let mut reverse = reverse;
        reverse.canonicalize();
        assert_eq!(scope, reverse);
        let view = View {
            only: Some(["paid".into()].into()),
            rename: [("paid".into(), "active".into())].into(),
            prefix: "is_".into(),
            ..Default::default()
        };
        assert_eq!(view.name("paid"), Some("is_active".into()));
        assert_eq!(view.name("other"), None);
    }
}

/// Traverse explicit namespace views directly from current Name ranges.
/// The visited path is transient; includes never copy candidates into a catalog.
pub(crate) fn visible_names(
    scope: &FileScope,
    wanted: Option<&str>,
    mut load: impl FnMut(
        &NameNamespace,
        Option<&BTreeSet<String>>,
    ) -> Result<(Vec<CellNameKey>, Vec<Import>), crate::CoreError>,
) -> Result<
    (
        BTreeSet<(crate::storage::CellNameKey, String)>,
        BTreeSet<crate::storage::CellNameKey>,
    ),
    crate::CoreError,
> {
    fn visit(
        import: &Import,
        outer: &[View],
        wanted: Option<&str>,
        active: &mut BTreeSet<NameNamespace>,
        load: &mut impl FnMut(
            &NameNamespace,
            Option<&BTreeSet<String>>,
        ) -> Result<(Vec<CellNameKey>, Vec<Import>), crate::CoreError>,
        names: &mut BTreeSet<(CellNameKey, String)>,
        checked: &mut BTreeSet<CellNameKey>,
    ) -> Result<(), crate::CoreError> {
        checked.insert(match wanted {
            Some(_) => CellNameKey::NamespaceIncludes {
                namespace: import.namespace.clone(),
            },
            None => CellNameKey::NamespaceMembers {
                namespace: import.namespace.clone(),
            },
        });
        if !active.insert(import.namespace.clone()) {
            return Ok(());
        }
        let views = import
            .views
            .iter()
            .chain(outer)
            .cloned()
            .collect::<Vec<_>>();
        // Invert each view: a read of one name loads only the members that can
        // appear under it, not the whole namespace (review 8, 4.5).
        let originals = wanted.map(|wanted| {
            views
                .iter()
                .rev()
                .fold(BTreeSet::from([wanted.to_owned()]), |names, view| {
                    names.iter().flat_map(|name| view.originals(name)).collect()
                })
        });
        let (members, includes) = load(&import.namespace, originals.as_ref())?;
        let mut members = members.into_iter().collect::<BTreeSet<_>>();
        if let Some(originals) = originals {
            // Retain absent leaf subscriptions.
            members.retain(|key| {
                key.member()
                    .is_some_and(|(_, name)| originals.contains(name))
            });
            for name in originals {
                checked.insert(CellNameKey::MetricFamily {
                    namespace: import.namespace.clone(),
                    name: name.clone(),
                });
                let key = CellNameKey::object(import.namespace.clone(), name);
                checked.insert(key.clone());
                members.insert(key);
            }
        }
        for key in members {
            let Some((_, original)) = key.member() else {
                continue;
            };
            let visible = views
                .iter()
                .try_fold(original.to_owned(), |name, view| view.name(&name));
            if let Some(visible) = visible {
                names.insert((key, visible));
            }
        }
        for include in includes {
            visit(&include, &views, wanted, active, load, names, checked)?;
        }
        active.remove(&import.namespace);
        Ok(())
    }
    let mut names = BTreeSet::new();
    let mut checked = BTreeSet::new();
    for import in &scope.imports {
        visit(
            import,
            &[],
            wanted,
            &mut BTreeSet::new(),
            &mut load,
            &mut names,
            &mut checked,
        )?;
    }
    Ok((names, checked))
}
