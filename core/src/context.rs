//! A semantic context for one engine session, owned by its Rust coordinator.
use std::cell::RefCell;
use std::rc::Rc;
pub(crate) struct CoreContext {
    pub store: Rc<crate::storage::Store>,
    pub stats: crate::diagnostics::Stats,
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
        self.project_stores.flush()
    }
    pub(crate) fn clear_decoded(&self) {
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
                self.store.finish_command()?;
                self.clear_decoded();
                self.store.saved_names_end();
                Ok(())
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
