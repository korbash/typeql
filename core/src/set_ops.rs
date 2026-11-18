//! Pure set operations shared by inference and declaration adapters.
use crate::sets::{Engine, Node};

pub(crate) fn public_union(
    engine: &mut Engine,
    a: &str,
    b: &str,
    null: &str,
) -> Result<String, crate::CoreError> {
    if a != null && b != null && !(engine.node(a)?.base_union && engine.node(b)?.base_union) {
        return Err("| accepts base dimensions, products and their unions; use intersection for derived dimensions".into());
    }
    engine.combine("union", a, b)
}
pub(crate) fn nonnull(
    engine: &mut Engine,
    t: &str,
    null: &str,
) -> Result<String, crate::CoreError> {
    if engine.disjoint(t, null)? {
        return Ok(t.into());
    }
    if engine.subtype(t, null)? {
        return Ok("0".into());
    }
    let n = engine.node(t)?;
    if n.tag == "union" {
        let mut result = "0".to_owned();
        for part in &n.parts {
            let part = nonnull(engine, part, null)?;
            result = engine.combine("union", &result, &part)?;
        }
        return Ok(result);
    }
    let not = engine.negate(null)?;
    engine.combine("intersection", t, &not)
}
pub(crate) fn product(engine: &mut Engine, a: &str, b: &str) -> Result<String, crate::CoreError> {
    if a == "0" || b == "0" {
        return Ok("0".into());
    }
    let mut n = Node::syntax(format!("p({a},{b})"), "product");
    n.left = a.into();
    n.right = b.into();
    n.base_union = engine.node(a)?.base_union && engine.node(b)?.base_union;
    engine.insert(n)
}
