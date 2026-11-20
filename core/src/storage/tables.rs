//! The complete semantic schema. Initialization and snapshot handles
//! consume this registry; table lists must not be copied into callers.
macro_rules! tables {
    ($normal:ident, $multi:ident) => {
        $normal!(crate::storage::META);
        $normal!(crate::storage::FILE_PENDING);
        $normal!(crate::storage::cells::CELLS);
        $normal!(crate::storage::cells::RESULTS);
        $normal!(crate::storage::cells::users::REFCOUNT);
        $multi!(crate::storage::cells::users::CELL_USERS);
        $multi!(crate::storage::cells::users::NAME_USERS);
        $normal!(crate::storage::cells::CELL_NAMES);
        $normal!(crate::storage::cells::FILE_SCOPES);
        $normal!(crate::storage::calls::CALLS);
        $normal!(crate::storage::bindings::BINDINGS);
        $normal!(crate::storage::source::REGIONS);
        $multi!(crate::storage::source::REGION_FILES);
        $normal!(crate::storage::FILES);
        $normal!(crate::storage::modules::MODULES);
    };
}

