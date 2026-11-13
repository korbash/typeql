//! The complete semantic schema. Initialization, reset and snapshot handles
//! consume this registry; table lists must not be copied into callers.
macro_rules! tables {
    ($normal:ident, $multi:ident) => {
        $normal!(crate::storage::transaction::INDEXED, Other, reset);
        $normal!(crate::storage::META, Other, retain);
        $normal!(crate::storage::FILE_PENDING, Other, reset);
        $normal!(crate::storage::cells::CELLS, Other, reset);
        $normal!(crate::storage::cells::RESULTS, Other, reset);
        $normal!(crate::storage::cells::users::REFCOUNT, Other, reset);
        $multi!(crate::storage::cells::users::CELL_USERS, Other, reset);
        $multi!(crate::storage::cells::users::NAME_USERS, Other, reset);
        $normal!(crate::storage::cells::inference::TYPES, Other, reset);
        $normal!(crate::storage::cells::CELL_NAMES, Other, reset);
        $normal!(crate::storage::calls::CALLS, Other, reset);
        $normal!(crate::storage::OBJECTS, Version, reset);
        $normal!(crate::storage::READINESS, Proof, reset);
        $normal!(crate::storage::names::INPUTS, Other, reset);
        $normal!(crate::storage::names::VERSIONS, Version, reset);
        $normal!(crate::storage::codec::POSITIONS, Other, reset);
        $normal!(crate::storage::codec::CARRIERS, Other, reset);
        $normal!(crate::storage::source::SYMBOLS, Other, reset);
        $normal!(crate::storage::REFERENCES, Proof, reset);
        $normal!(crate::storage::FILE_INPUTS, Version, retain);
        $normal!(crate::storage::source::REGIONS, Version, reset);
        $normal!(crate::storage::source::REGION_IDS, Other, reset);
        $multi!(crate::storage::source::FILE_OBJECTS, Other, reset);
        $multi!(crate::storage::source::REGION_FILES, Other, reset);
        $multi!(crate::storage::source::MODULE_FILES, Other, reset);
        $normal!(crate::storage::FILES, Proof, retain);
        $normal!(crate::storage::FILE_PATHS, Other, retain);
        $normal!(crate::storage::LOOKUP, Other, reset);
        $normal!(crate::storage::FORMULAS, Other, reset);
        $normal!(crate::storage::FORMULA_KEYS, Other, reset);
        $multi!(crate::storage::NAMES, Other, reset);
        $normal!(crate::storage::SELECTORS, Other, reset);
        $normal!(crate::storage::TYPE_KEYS, Other, reset);
        $multi!(crate::storage::DEPENDENCIES, Proof, reset);
        $multi!(crate::storage::DEPENDENTS, Proof, reset);
        $normal!(crate::storage::checks::CHECKS, Proof, reset);
        $normal!(crate::storage::modules::MODULES, Other, reset);
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    Other,
    Proof,
    Version,
}
pub(super) fn effect(name: &str) -> Effect {
    use redb::{MultimapTableHandle, TableHandle};
    macro_rules! entry {
        ($definition:path, $effect:ident, $reset:ident) => {
            if name == $definition.name() {
                return Effect::$effect;
            }
        };
    }
    tables!(entry, entry);
    Effect::Other
}
