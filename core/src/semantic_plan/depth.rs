//! Bound on cell chains. Evaluation, the storage codec and SQL follow input
//! chains and plans recursively, so a result deeper than the bound becomes an
//! ordinary diagnostic instead of exhausting a stack or a quadratic walk.

/// Longest input chain a cell result may end.
pub(crate) const MAX_FORMULA_DEPTH: usize = 1024;

pub(crate) fn depth_error() -> crate::error::SemanticError {
    crate::error::SemanticError::new(
        crate::error::SemanticErrorKind::NestingDepth,
        format!("formula nesting depth exceeds {MAX_FORMULA_DEPTH}"),
    )
}
