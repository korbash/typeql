//! Expression syntax is resolved here, after names have become cell inputs.
//! Lua supplies lexical references and never chooses a field or an overload.
use super::*;
mod history;
mod images;
pub(super) use images::identifier;

mod lexical;
mod members;
mod products;
mod sdk;

mod calls;
mod construction;
mod expression;
