//! Only a file loader can confer a project source on a compiled Lua chunk.
use super::*;
use mlua::ChunkMode;
use std::collections::HashSet;

pub(super) struct Sources {
    sdk_root: PathBuf,
    files: RefCell<HashSet<String>>,
    roots: Table,
    executing: RefCell<Option<String>>,
}

pub(super) struct ActiveFile<'a> {
    executing: &'a RefCell<Option<String>>,
    previous: Option<String>,
}

impl Drop for ActiveFile<'_> {
    fn drop(&mut self) {
        self.executing.replace(self.previous.take());
    }
}

pub(super) struct FileFrame {
    pub path: String,
    pub line: usize,
    pub top_level: bool,
}

#[derive(Default)]
pub(super) struct StackSite {
    pub access: Option<FileFrame>,
    pub diagnostic: Option<FileFrame>,
}

impl Sources {
    pub fn new(lua: &Lua, sdk_root: PathBuf) -> mlua::Result<Self> {
        let roots = lua.create_table()?;
        let meta = lua.create_table()?;
        meta.set("__mode", "k")?;
        roots.set_metatable(Some(meta))?;
        Ok(Self {
            sdk_root,
            files: RefCell::new(HashSet::new()),
            roots,
            executing: RefCell::default(),
        })
    }

    pub fn register(&self, path: &str, chunk: &Function) -> mlua::Result<()> {
        let info = chunk.info();
        let Some(source) = info.source.as_deref().and_then(source_path) else {
            return Ok(());
        };
        if info.what == "main" && source == absolute(path)? {
            self.files.borrow_mut().insert(source);
            self.roots.raw_set(chunk.clone(), true)?;
        }
        Ok(())
    }

    pub fn project_chunk(
        &self,
        lua: &Lua,
        path: String,
        environment: Table,
    ) -> mlua::Result<(Function, mlua::String)> {
        let path = absolute(&path)?;
        let source = std::fs::read(&path).map_err(external)?;
        let chunk = lua
            .load(&source)
            .set_name(format!("@{path}"))
            .set_mode(ChunkMode::Text)
            .set_environment(environment)
            .into_function()?;
        self.register(&path, &chunk)?;
        Ok((chunk, lua.create_string(&source)?))
    }

    pub fn callable_file(&self, callable: &Function) -> Option<String> {
        let info = callable.info();
        let path = source_path(info.source.as_deref()?)?;
        if !self.files.borrow().contains(&path)
            || Path::new(&path).starts_with(&self.sdk_root)
            || info.what == "main" && !self.is_root(callable)
        {
            return None;
        }
        Some(path)
    }

    pub fn enter(&self, path: String) -> ActiveFile<'_> {
        ActiveFile {
            executing: &self.executing,
            previous: self.executing.replace(Some(path)),
        }
    }

    pub fn diagnostic_file(&self) -> Option<String> {
        self.executing.borrow().clone()
    }

    fn is_root(&self, chunk: &Function) -> bool {
        self.roots.raw_get::<bool>(chunk.clone()).unwrap_or(false)
    }

    pub fn stack_site(&self, lua: &Lua, stop: Option<&Function>, sdk_caller: bool) -> StackSite {
        enum Frame {
            Stop,
            Skip,
            Dynamic,
            File(FileFrame),
        }

        let mut first_sdk = None;
        let mut dynamic = false;
        for level in 0.. {
            let frame = lua.inspect_stack(level, |frame| {
                if stop.is_some_and(|stop| *stop == frame.function()) {
                    return Frame::Stop;
                }
                let source = frame.source();
                if source.what == "C" {
                    return Frame::Skip;
                }
                let Some(path) = source.source.as_deref().and_then(source_path) else {
                    return Frame::Dynamic;
                };
                if !self.files.borrow().contains(&path)
                    || source.what == "main" && !self.is_root(&frame.function())
                {
                    return Frame::Dynamic;
                }
                if Path::new(&path).starts_with(&self.sdk_root) {
                    if !sdk_caller || first_sdk.get_or_insert_with(|| path.clone()) == &path {
                        return Frame::Skip;
                    }
                } else if sdk_caller {
                    return Frame::Skip;
                }
                Frame::File(FileFrame {
                    path,
                    line: frame.current_line().unwrap_or(1),
                    top_level: source.what == "main",
                })
            });
            match frame {
                None | Some(Frame::Stop) => break,
                Some(Frame::Skip) => (),
                Some(Frame::Dynamic) => dynamic = true,
                Some(Frame::File(frame)) => {
                    return if dynamic && !sdk_caller {
                        StackSite {
                            access: None,
                            diagnostic: Some(frame),
                        }
                    } else {
                        StackSite {
                            access: Some(frame),
                            diagnostic: None,
                        }
                    };
                }
            }
        }
        StackSite::default()
    }
}

fn absolute(path: &str) -> mlua::Result<String> {
    std::path::absolute(Path::new(&path.replace('\\', "/")))
        .map(|path| crate::platform::normalized(&path))
        .map_err(external)
}

fn source_path(source: &str) -> Option<String> {
    absolute(source.strip_prefix('@')?).ok()
}

// A caller can choose a display label for a dynamic chunk. It never confers a
// file identity, even when it spells the name of an already loaded module.
pub(super) fn detach_dynamic_load(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    let load: Function = globals.get("load")?;
    globals.set(
        "load",
        lua.create_function(move |lua, mut args: MultiValue| {
            if let Some(LuaValue::String(name)) = args.get_mut(1) {
                if let Some(path) = name.as_bytes().strip_prefix(b"@") {
                    let mut label = Vec::with_capacity(1 + path.len());
                    label.push(b'=');
                    label.extend_from_slice(path);
                    *name = lua.create_string(&label)?;
                }
            }
            let environment = args.get(3).cloned();
            let values = load.call::<MultiValue>(args)?;
            let Some(LuaValue::Function(chunk)) = values.front() else {
                return Ok(values);
            };
            if !chunk
                .info()
                .source
                .as_deref()
                .is_some_and(|name| name.starts_with('@'))
            {
                return Ok(values);
            }
            // Lua bytecode can carry a source label even with a new chunk name.
            let mut neutral = MultiValue::from_vec(vec![
                LuaValue::String(lua.create_string(chunk.dump(true))?),
                LuaValue::String(lua.create_string("=(dynamic Lua chunk)")?),
                LuaValue::String(lua.create_string("b")?),
            ]);
            if let Some(environment) = environment {
                neutral.push_back(environment);
            }
            load.call::<MultiValue>(neutral)
        })?,
    )
}
