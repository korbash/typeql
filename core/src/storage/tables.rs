//! The complete semantic schema. Initialization, reset and snapshot handles
//! consume this registry; table lists must not be copied into callers.
macro_rules! tables {
    ($normal:ident, $multi:ident) => {
        $normal!(crate::storage::META, Other, retain);
        $normal!(crate::storage::FILE_PENDING, Other, reset);
        $normal!(crate::storage::cells::CELLS, Other, reset);
        $normal!(crate::storage::cells::RESULTS, Other, reset);
        $normal!(crate::storage::cells::users::REFCOUNT, Other, reset);
        $multi!(crate::storage::cells::users::CELL_USERS, Other, reset);
        $multi!(crate::storage::cells::users::NAME_USERS, Other, reset);
        $normal!(crate::storage::cells::CELL_NAMES, Other, reset);
        $normal!(crate::storage::cells::FILE_SCOPES, Other, reset);
        $normal!(crate::storage::calls::CALLS, Other, reset);
        $normal!(crate::storage::OBJECTS, Other, reset);
        $normal!(crate::storage::codec::POSITIONS, Other, reset);
        $normal!(crate::storage::codec::CARRIERS, Other, reset);
        $normal!(crate::storage::source::SYMBOLS, Other, reset);
        $normal!(crate::storage::source::REGIONS, Other, reset);
        $multi!(crate::storage::source::REGION_FILES, Other, reset);
        $normal!(crate::storage::FILES, Other, retain);
        $normal!(crate::storage::LOOKUP, Other, reset);
        $normal!(crate::storage::FORMULAS, Other, reset);
        $normal!(crate::storage::FORMULA_KEYS, Other, reset);
        $multi!(crate::storage::NAMES, Other, reset);
        $normal!(crate::storage::SELECTORS, Other, reset);
        $normal!(crate::storage::TYPE_KEYS, Other, reset);
        $normal!(crate::storage::modules::MODULES, Other, reset);
    };
}

