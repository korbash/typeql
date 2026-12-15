//! Structural identities, independent of the database schema.
//!
//! The original canonical form is named MessagePack. The ordered tuple,
//! discriminants, field names, omitted defaults and lexical order of BTreeMap
//! entries are significant. In particular CellId inputs use their hex form.
//! Changing these bytes affects downstream identities, including published
//! contracts. Keep tags stable and make new optional fields absent by default.
use crate::CoreError;
use serde::Serialize;

pub(crate) fn key<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, CoreError> {
    rmp_serde::to_vec_named(value)
        .map_err(|error| CoreError::Internal(format!("canonical key: {error}")))
}

#[cfg(test)]
mod tests {
    use crate::{
        semantic_plan::identity::NominalDeclKey,
        storage::{cell_operation::Operation, CellFormula, CellInput, CellNameKey},
    };

    // Pinned to the pre-split (bbefef3e) named MessagePack representation.
    // The second vector checks both a symbolic name and a selected cell.
    #[test]
    fn published_dimension_and_name_selection_keep_their_ids() {
        let item = CellFormula {
            operation: Operation::Dimension {
                declaration: NominalDeclKey {
                    namespace: "shop".into(),
                    name: "Item".into(),
                },
            },
            inputs: vec![],
        };
        let id = item.id().unwrap();
        assert_eq!(
            id.to_string(),
            "597b9b5a7eabace1e4edd7bd5e1bf0b5b8183887f5423a5270d8638a1746c374"
        );
        let key = CellNameKey::object("shop", "Item");
        let selected = CellFormula {
            operation: Operation::NamedValue {
                key: key.clone(),
                condition: None,
            },
            inputs: vec![CellInput::Name(key), CellInput::Cell(id)],
        };
        assert_eq!(
            selected.id().unwrap().to_string(),
            "e136a941ed74cdc99cd66f8329b7b0072cef53648a1e1b6abbcd06413e47de43"
        );
    }
}
