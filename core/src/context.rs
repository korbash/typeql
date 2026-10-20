//! One semantic context per native Lua module; released by Lua's collector.
use std::cell::RefCell;
use std::rc::Rc;
pub(crate) struct CoreContext {
    pub store: Rc<crate::storage::Store>,
    pub stats: crate::diagnostics::Stats,
    pub arena: RefCell<crate::arena::Arena>,
    pub sets: RefCell<crate::sets::Engine>,
    pub types: RefCell<crate::storage::ObjectMap<usize, crate::types::Dimension>>,
    pub catalog: RefCell<crate::catalog::Catalog>,
    pub explorer: crate::storage::LazyRecord<crate::explorer::Store>,
    command: std::cell::Cell<bool>,
}
impl Default for CoreContext {
    fn default() -> Self {
        Self::new(crate::storage::Store::memory().expect("create semantic store"))
    }
}
impl CoreContext {
    pub(crate) fn configured() -> Result<Self, String> {
        let path = std::env::var_os("TYPEQL_STORE_FILE").or_else(|| {
            std::env::var_os("TYPEQL_ROOT").map(|root| {
                std::path::PathBuf::from(root)
                    .join(".typeql/model.redb")
                    .into_os_string()
            })
        });
        let store = match path {
            Some(path) if path == ":memory:" => crate::storage::Store::memory()?,
            Some(path) => {
                use sha2::{Digest, Sha256};
                let store = crate::storage::Store::shared(std::path::Path::new(&path))?;
                let engine = std::env::var("TYPEQL_ENGINE_HASH")
                    .ok()
                    .or_else(|| {
                        std::env::var_os("TYPEQL_CORE_LIBRARY")
                            .and_then(|path| std::fs::read(path).ok())
                            .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
                    })
                    .unwrap_or_default();
                // The syntax helper is an engine artifact, not a model input.
                // Fingerprint it once per owner instead of hashing its binary
                // at every semantic command boundary.
                let helper = std::env::var_os("TYPEQL_LSP_BIN")
                    .map(std::path::PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("TYPEQL_LIBRARY_ROOT").map(|root| {
                            std::path::PathBuf::from(root)
                                .join("bin")
                                .join(format!("typeql{}", std::env::consts::EXE_SUFFIX))
                        })
                    });
                let mut identity = Sha256::new();
                identity.update(engine.as_bytes());
                if let Some(helper) = helper {
                    identity.update(b"syntax-helper");
                    identity.update(std::fs::read(helper).unwrap_or_default());
                }
                let engine = format!("{:x}", identity.finalize());
                store.configure(&std::env::var("TYPEQL_ROOT").unwrap_or_default(), &engine)?;
                store
            }
            None => crate::storage::Store::memory()?,
        };
        Ok(Self::new(store))
    }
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
            explorer: crate::storage::LazyRecord::new(
                Rc::clone(&store),
                crate::storage::Role::Explorer,
            ),
            command: std::cell::Cell::new(false),
            store,
        }
    }
    pub(crate) fn flush(&self) -> Result<(), String> {
        self.arena.borrow_mut().flush()?;
        self.sets.borrow_mut().flush()?;
        self.types.borrow_mut().flush()?;
        self.catalog.borrow_mut().flush()?;
        self.explorer.flush()
    }
    pub(crate) fn clear_decoded(&self) {
        self.arena.borrow_mut().clear_decoded();
        self.sets.borrow_mut().clear_decoded();
        self.types.borrow_mut().clear_decoded();
        self.catalog.borrow_mut().clear_decoded();
        self.explorer.clear_decoded();
    }
    pub(crate) fn command(&self, method: &str) -> Result<(), String> {
        match method {
            "begin" => {
                if self.command.get() {
                    return Err("nested semantic command".into());
                }
                self.store.start_command()?;
                self.command.set(true);
                Ok(())
            }
            "commit" => {
                if !self.command.get() {
                    return Err("no active semantic command".into());
                }
                self.flush()?;
                self.store.commit()?;
                self.clear_decoded();
                self.command.set(false);
                self.store.finish_command()
            }
            "abort" => {
                self.clear_decoded();
                self.command.set(false);
                self.store.abort()?;
                self.store.finish_command()
            }
            _ => Err(format!("unknown storage command {method}")),
        }
    }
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
