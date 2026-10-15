//! One semantic context per native Lua module; released by Lua's collector.
use std::cell::RefCell;
use std::rc::Rc;
#[derive(Default)]
pub(crate) struct CoreContext {
    pub stats: crate::diagnostics::Stats,
    pub arena: RefCell<crate::arena::Arena>,
    pub sets: RefCell<crate::sets::Engine>,
    pub types: RefCell<std::collections::HashMap<usize, crate::types::Dimension>>,
    pub catalog: RefCell<crate::catalog::Catalog>,
    pub explorer: RefCell<crate::explorer::Store>,
}
thread_local! {static CURRENT: RefCell<Rc<CoreContext>> = RefCell::new(Rc::new(CoreContext::default()));}
pub(crate) fn with<T>(f: impl FnOnce(&CoreContext) -> T) -> T {
    let context = CURRENT.with(|c| Rc::clone(&c.borrow()));
    f(&context)
}
pub(crate) fn enter<T>(context: Rc<CoreContext>, f: impl FnOnce() -> T) -> T {
    struct Restore(Rc<CoreContext>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|c| *c.borrow_mut() = Rc::clone(&self.0));
        }
    }
    let _restore = Restore(CURRENT.with(|c| c.replace(context)));
    f()
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn isolated_contexts_are_released_and_nested_calls_restore_the_owner() {
        let first = Rc::new(CoreContext::default());
        let weak = Rc::downgrade(&first);
        enter(Rc::clone(&first), || {
            let id =
                crate::arena::evaluate(&json!({"method":"put","node":{"tag":"literal","value":7}}))
                    .unwrap();
            enter(Rc::new(CoreContext::default()), || {
                assert!(crate::arena::evaluate(&json!({"method":"get","id":id})).is_err())
            });
            assert_eq!(
                crate::arena::evaluate(&json!({"method":"get","id":id})).unwrap()["value"],
                7
            );
        });
        drop(first);
        assert!(weak.upgrade().is_none());
    }
}
