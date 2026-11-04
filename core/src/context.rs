//! A semantic context for one engine session, owned by its Rust coordinator.
use std::cell::RefCell;
use std::rc::Rc;
pub(crate) struct CoreContext {
    pub store: Rc<crate::storage::Store>,
    pub stats: crate::diagnostics::Stats,
    pub arena: RefCell<crate::arena::Arena>,
    pub sets: RefCell<crate::sets::Engine>,
    pub types: RefCell<crate::storage::ObjectMap<usize, crate::types::Dimension>>,
    pub catalog: RefCell<crate::catalog::Catalog>,
    pub explorer: RefCell<crate::explorer::State>,
    pub module_graph: RefCell<crate::module_graph::Graph>,
    pub project_stores: crate::project_stores::Stores,
    command: std::cell::Cell<bool>,
    failure: RefCell<Option<crate::error::CoreError>>,
    poisoned: std::cell::Cell<bool>,
}
impl Default for CoreContext {
    fn default() -> Self {
        Self::new(crate::storage::Store::memory().expect("create semantic store"))
    }
}
impl CoreContext {
    pub(crate) fn new(store: Rc<crate::storage::Store>) -> Self {
        Self {
            arena: RefCell::new(crate::arena::Arena::new(Rc::clone(&store))),
            sets: RefCell::new(crate::sets::Engine::new(Rc::clone(&store))),
            types: RefCell::new(crate::storage::ObjectMap::new(
                Rc::clone(&store),
                crate::storage::Role::Dimension,
            )),
            catalog: RefCell::new(crate::catalog::Catalog::new(Rc::clone(&store))),
            stats: crate::diagnostics::Stats::default(),
            explorer: RefCell::new(crate::explorer::State::default()),
            module_graph: RefCell::new(crate::module_graph::Graph::default()),
            project_stores: Default::default(),
            command: std::cell::Cell::new(false),
            failure: RefCell::new(None),
            poisoned: std::cell::Cell::new(false),
            store,
        }
    }
    pub(crate) fn flush(&self) -> Result<(), crate::CoreError> {
        self.module_graph.borrow_mut().flush()?;
        self.project_stores.flush()?;
        let trace = std::env::var_os("TYPEQL_STORAGE_TRACE").is_some();
        let mut started = std::time::Instant::now();
        let mut phase = |name: &str| {
            if trace {
                eprintln!(
                    "typeql-flush: phase={name} elapsed_ms={}",
                    started.elapsed().as_millis()
                );
            }
            started = std::time::Instant::now();
        };
        self.store.begin_native_publication();
        let result = (|| {
            self.sets.borrow_mut().flush()?;
            phase("sets");
            self.arena.borrow_mut().flush()?;
            phase("arena");
            self.types.borrow_mut().flush()?;
            phase("dimensions");
            self.catalog.borrow_mut().flush()?;
            phase("catalog");
            Ok(())
        })();
        self.store.finish_native_publication(result.is_ok())?;
        phase("proofs");
        result
    }
    pub(crate) fn clear_decoded(&self) {
        self.arena.borrow_mut().clear_decoded();
        self.sets.borrow_mut().clear_decoded();
        self.types.borrow_mut().clear_decoded();
        self.catalog.borrow_mut().clear_decoded();
        *self.explorer.borrow_mut() = crate::explorer::State::default();
    }
    pub(crate) fn command(&self, method: &str) -> Result<(), crate::CoreError> {
        match method {
            "begin" => {
                if self.poisoned.get() {
                    return Err(crate::CoreError::Internal(
                        "semantic command was rolled back; restart its Lua owner".into(),
                    ));
                }
                if self.command.get() {
                    return Err("nested semantic command".into());
                }
                self.failure.borrow_mut().take();
                self.store.start_command()?;
                self.command.set(true);
                self.project_stores.begin()?;
                Ok(())
            }
            "commit" => {
                if let Some(error) = self.failure.borrow().as_ref() {
                    return Err(error.clone());
                }
                if !self.command.get() {
                    return Err("no active semantic command".into());
                }
                self.flush()?;
                self.project_stores.finish("commit")?;
                self.store.commit()?;
                self.command.set(false);
                self.store.finish_command()
            }
            "abort" => {
                self.poisoned.set(true);
                self.clear_decoded();
                self.command.set(false);
                self.project_stores.finish("abort")?;
                self.store.abort()?;
                self.store.finish_command()
            }
            _ => Err(format!("unknown storage command {method}").into()),
        }
    }
    pub(crate) fn fail(&self, error: crate::error::CoreError) {
        if self.command.get() && error.invalidates_command() && self.failure.borrow().is_none() {
            *self.failure.borrow_mut() = Some(error);
        }
    }
    pub(crate) fn notification_failed(&self, error: crate::error::CoreError) {
        if self.command.get() && self.failure.borrow().is_none() {
            *self.failure.borrow_mut() = Some(error);
        }
    }
}
fn initial_context() -> Option<Rc<CoreContext>> {
    // Unit tests exercise internal algorithms directly; production entry points
    // must enter an explicitly owned context and never create a hidden database.
    #[cfg(test)]
    {
        Some(Rc::new(CoreContext::default()))
    }
    #[cfg(not(test))]
    {
        None
    }
}
thread_local! {static CURRENT: RefCell<Option<Rc<CoreContext>>> = RefCell::new(initial_context());}
pub(crate) fn with<T>(f: impl FnOnce(&CoreContext) -> T) -> T {
    let context = current();
    f(&context)
}
pub(crate) fn current() -> Rc<CoreContext> {
    CURRENT
        .with(|c| c.borrow().clone())
        .expect("TypeQL requires an explicit Engine context")
}
pub(crate) fn is_entered() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}
pub(crate) fn enter<T>(context: Rc<CoreContext>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Rc<CoreContext>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|c| *c.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(CURRENT.with(|c| c.replace(Some(context))));
    f()
}

pub(crate) fn with_sets<T>(
    f: impl FnOnce(&mut crate::sets::Engine) -> Result<T, crate::CoreError>,
) -> Result<T, crate::CoreError> {
    crate::context::with(|context| f(&mut context.sets.borrow_mut()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn failures_are_scoped_to_the_active_command_and_keep_their_code() {
        let context = CoreContext::default();
        context.fail(crate::CoreError::InputConflict("changed".into()));
        assert!(context.failure.borrow().is_none());
        context.command("begin").unwrap();
        context.command("commit").unwrap();
        context.fail(crate::CoreError::Internal("outside command".into()));
        context.command("begin").unwrap();
        context.fail(crate::CoreError::InputConflict("changed".into()));
        context.fail(crate::CoreError::Internal("later failure".into()));
        assert_eq!(
            context.command("commit").unwrap_err(),
            crate::CoreError::InputConflict("changed".into())
        );
        context.command("abort").unwrap();
    }
    #[test]
    fn persisted_formula_dag_reopens_in_a_fresh_owner_and_keeps_shared_arguments() {
        let path = std::env::temp_dir().join(format!(
            "typeql-context-{}-{}.redb",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let formula;
        let child;
        {
            let context = Rc::new(CoreContext::new(
                crate::storage::Store::open(&path).unwrap(),
            ));
            (formula, child) = enter(context, || {
                with(|c| c.command("begin")).unwrap();
                let child = crate::arena::put(json!({"tag":"literal","value":7})).unwrap();
                let formula = crate::arena::put(
                    json!({"tag":"binary","operator":"+","left":child,"right":child}),
                )
                .unwrap();
                with(|c| c.command("commit")).unwrap();
                with(|c| c.command("begin")).unwrap();
                assert_eq!(crate::arena::node(formula).unwrap()["left"], child);
                assert_eq!(
                    crate::arena::put(
                        json!({"tag":"binary","operator":"+","left":child,"right":child})
                    )
                    .unwrap(),
                    formula
                );
                with(|c| c.command("commit")).unwrap();
                (formula, child)
            });
        }
        {
            let context = Rc::new(CoreContext::new(
                crate::storage::Store::open(&path).unwrap(),
            ));
            enter(context, || {
                with(|c| c.command("begin")).unwrap();
                let restored = crate::arena::node(formula).unwrap();
                assert_eq!(restored["left"], child);
                assert_eq!(restored["right"], child);
                assert_eq!(crate::arena::node(child).unwrap()["value"], 7);
                assert_eq!(crate::arena::put(restored).unwrap(), formula);
                with(|c| c.command("commit")).unwrap();
            });
        }
        std::fs::remove_file(path).unwrap();
    }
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
