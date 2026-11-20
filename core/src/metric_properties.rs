//! Nullability and unused metadata for immutable metric plans.
use crate::model::MetricShape;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Semantic properties of immutable parent metrics.
#[derive(Clone, Debug)]
pub(crate) struct ParentProperties {
    pub shape: MetricShape,
    pub nullable: bool,
    pub unused: bool,
    pub unused_origins: Option<Vec<String>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Properties {
    pub nullable: bool,
    pub unused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused_origins: Option<Vec<String>>,
}
pub(crate) struct PropertyDeclaration<'a> {
    pub shape: MetricShape,
    pub nullable: Option<bool>,
    pub explicit_returns: bool,
    pub unused: bool,
    pub unused_origins: Option<&'a [String]>,
    pub name: Option<&'a str>,
}
/// One semantic body, independent of transport and native storage. An explicit
/// contract controls nullability; unused origins propagate in stable order.
pub(crate) fn infer_properties(
    declaration: PropertyDeclaration<'_>,
    parents: &[ParentProperties],
) -> Properties {
    let nullable = declaration.nullable.unwrap_or_else(|| {
        !declaration.explicit_returns
            && declaration.shape == MetricShape::Scalar
            && parents
                .iter()
                .any(|p| p.shape == MetricShape::Scalar && p.nullable)
    });
    let mut unused = declaration.unused;
    let mut origins = declaration.unused_origins.map(<[String]>::to_vec);
    if unused {
        if origins.is_none() {
            origins = Some(vec![declaration.name.unwrap_or("<unused metric>").into()]);
        }
    } else {
        let mut found = BTreeSet::new();
        for parent in parents.iter().filter(|p| p.unused) {
            unused = true;
            found.extend(parent.unused_origins.iter().flatten().cloned());
        }
        if unused && !found.is_empty() {
            origins = Some(found.into_iter().collect());
        }
    }
    Properties {
        nullable,
        unused,
        unused_origins: origins,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_inherits_nullable_and_unused_metadata_from_immutable_parents() {
        let parent = ParentProperties {
            shape: MetricShape::Scalar,
            nullable: true,
            unused: true,
            unused_origins: Some(vec!["Hidden".into()]),
        };
        for (nullable, explicit_returns, expected) in [
            (None, false, true),
            (None, true, false),
            (Some(false), false, false),
        ] {
            let child = infer_properties(
                PropertyDeclaration {
                    shape: MetricShape::Scalar,
                    nullable,
                    explicit_returns,
                    unused: false,
                    unused_origins: None,
                    name: None,
                },
                std::slice::from_ref(&parent),
            );
            assert_eq!(child.nullable, expected);
            assert!(child.unused);
            assert_eq!(
                child.unused_origins.as_deref(),
                parent.unused_origins.as_deref()
            );
        }
    }
}
