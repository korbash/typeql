//! Only a file loader can confer a project source on a compiled Lua chunk.
use super::*;
use mlua::ChunkMode;
use std::collections::HashSet;

/// Largest model source file. Its text is part of a transport frame.
pub(super) const MODULE_SOURCE_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct Sources {
    sdk_root: PathBuf,
    files: RefCell<HashSet<String>>,
    roots: Table,
    executing: RefCell<Option<String>>,
    // Call sites of active coroutine resumes. A coroutine stack ends at its
    // body, so diagnostics fall back to the frame that resumed it.
    resumers: RefCell<Vec<Option<FileFrame>>>,
    // File facts computed by the native wrappers in the current command. Each
    // emitted record that names a file must consume a matching attestation.
    attested: RefCell<Vec<Attestation>>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Attestation {
    Default { path: String, top_level: bool },
    Access { path: String },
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

#[derive(Clone)]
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
            resumers: RefCell::default(),
            attested: RefCell::default(),
        })
    }

    pub fn attest(&self, attestation: Attestation) {
        self.attested.borrow_mut().push(attestation);
    }

    pub fn clear_attestations(&self) {
        self.attested.borrow_mut().clear();
    }

    /// Consume the fact a native wrapper computed for this record.
    pub fn consume(&self, attestation: &Attestation) -> bool {
        let mut attested = self.attested.borrow_mut();
        let Some(index) = attested.iter().position(|item| item == attestation) else {
            return false;
        };
        attested.remove(index);
        true
    }

    /// A project file chunk loaded by a file loader, never an SDK source.
    pub fn is_project_file(&self, path: &str) -> bool {
        absolute(path).is_ok_and(|path| {
            self.files.borrow().contains(&path) && !Path::new(&path).starts_with(&self.sdk_root)
        })
    }

    pub fn resume(&self, lua: &Lua) {
        let site = self.stack_site(lua, None, false);
        let frame = site.access.or(site.diagnostic);
        self.resumers.borrow_mut().push(frame);
    }

    pub fn resumed(&self) {
        self.resumers.borrow_mut().pop();
    }

    /// The frame reported for a diagnostic at this site.
    pub fn diagnostic_location(site: &StackSite) -> Option<(String, usize)> {
        let frame = site.access.as_ref().or(site.diagnostic.as_ref())?;
        Some((frame.path.clone(), frame.line))
    }

    /// A frame of the SDK's own compiled sources.
    pub fn is_sdk_source(&self, source: Option<&str>) -> bool {
        source
            .and_then(source_path)
            .is_some_and(|path| Path::new(&path).starts_with(&self.sdk_root))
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
    ) -> mlua::Result<(Option<Function>, mlua::String)> {
        let path = absolute(&path)?;
        let source = std::fs::read(&path).map_err(external)?;
        // An unusable source is the module's own failure, reported as text.
        // The source crosses the process boundary with the module's declarations.
        let unusable = if source.len() > MODULE_SOURCE_BYTES {
            Some(format!(
                "module source has {} bytes; the limit is {MODULE_SOURCE_BYTES}",
                source.len()
            ))
        } else {
            std::str::from_utf8(&source).err().map(|error| {
                format!(
                    "module source is not valid UTF-8 at byte {}",
                    error.valid_up_to()
                )
            })
        };
        if let Some(message) = unusable {
            return Ok((None, lua.create_string(message)?));
        }
        let indexed = indexed_source(&source);
        let chunk = lua
            .load(indexed.as_ref())
            .set_name(format!("@{path}"))
            .set_mode(ChunkMode::Text)
            .set_environment(environment)
            .into_function()?;
        self.register(&path, &chunk)?;
        Ok((Some(chunk), lua.create_string(&source)?))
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
                None => {
                    return StackSite {
                        access: None,
                        diagnostic: self.resumers.borrow().last().cloned().flatten(),
                    }
                }
                Some(Frame::Stop) => break,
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

// The VM's index metamethod receives only a value. Preserve the syntax of
// the key before compiling, while keeping ordinary Lua table indexing and
// source line numbers intact.
pub(super) fn indexed_source(source: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    use std::{borrow::Cow, collections::BTreeMap};
    if !source.contains(&b'[') {
        return Cow::Borrowed(source);
    }
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&tree_sitter_lua::LANGUAGE.into()).is_err() {
        return Cow::Borrowed(source);
    }
    let Some(tree) = parser.parse(source, None) else {
        return Cow::Borrowed(source);
    };
    if tree.root_node().has_error() {
        return Cow::Borrowed(source);
    }
    let mut edits = BTreeMap::<usize, (usize, Option<&[u8]>)>::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "bracket_index_expression"
            && node.parent().is_none_or(|parent| parent.kind() != "variable_list")
            && node.child_by_field_name("field")
                .filter(|field| field.kind() == "number")
                .and_then(|field| std::str::from_utf8(&source[field.byte_range()]).ok())
                .and_then(integer_token)
                .is_some()
        {
            edits.entry(node.start_byte()).or_default().0 += 1;
            for child in node.children(&mut node.walk()) {
                match child.kind() {
                    "[" => edits.entry(child.start_byte()).or_default().1 = Some(b","),
                    "]" => edits.entry(child.start_byte()).or_default().1 = Some(b")"),
                    _ => {}
                }
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                if edits.is_empty() {
                    return Cow::Borrowed(source);
                }
                let mut output = Vec::with_capacity(source.len() + edits.len() * 8);
                let mut previous = 0;
                for (offset, (open, replacement)) in edits {
                    output.extend_from_slice(&source[previous..offset]);
                    for _ in 0..open {
                        output.extend_from_slice(b"__typeql_index(");
                    }
                    previous = offset;
                    if let Some(replacement) = replacement {
                        output.extend_from_slice(replacement);
                        previous += 1;
                    }
                }
                output.extend_from_slice(&source[previous..]);
                return Cow::Owned(output);
            }
        }
    }
}

pub(crate) fn integer_token(text: &str) -> Option<i64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok().map(|value| value as i64)
    } else {
        text.parse().ok()
    }
}

/// Keep loadfile's handling of a BOM and a first-line shell directive
/// when the index syntax requires compiling a file from a buffer.
pub(super) fn indexed_file(source: &[u8]) -> Option<Vec<u8>> {
    let source = source.strip_prefix(b"\xef\xbb\xbf").unwrap_or(source);
    let source = if source.starts_with(b"#") {
        &source[source.iter().position(|byte| *byte == b'\n')?..]
    } else {
        source
    };
    match indexed_source(source) {
        std::borrow::Cow::Owned(indexed) => Some(indexed),
        std::borrow::Cow::Borrowed(_) => None,
    }
}

// Lua bytecode can carry any source label, so every user-reachable loader
// accepts text only. The mode argument is replaced, never trusted.
pub(super) fn text_only_loaders(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    for (name, mode) in [("load", 2), ("loadfile", 1)] {
        let loader: Function = globals.get(name)?;
        globals.set(
            name,
            lua.create_function(move |lua, args: MultiValue| {
                let mut args = args.into_vec();
                if args.len() <= mode {
                    args.resize(mode + 1, LuaValue::Nil);
                }
                args[mode] = LuaValue::String(lua.create_string("t")?);
                let environment = args.get(mode + 1).and_then(|env| match env {
                    LuaValue::Table(table) => Some(table.clone()),
                    _ => None,
                }).unwrap_or_else(|| lua.globals());
                if let (LuaValue::Function(_), Some(LuaValue::String(text))) =
                    (environment.raw_get::<LuaValue>("__typeql_index")?, args.first())
                {
                    if name == "load" {
                        let bytes = text.as_bytes();
                        if let std::borrow::Cow::Owned(indexed) = indexed_source(bytes.as_ref()) {
                            args[0] = LuaValue::String(lua.create_string(indexed)?);
                        }
                    } else if let Some((path, source)) = text.to_str().ok().and_then(|path| {
                        std::fs::read(path.as_ref()).ok().map(|source| (path.to_string(), source))
                    }) {
                        if let Some(indexed) = indexed_file(&source) {
                            let chunk = lua.load(indexed)
                                .set_name(format!("@{path}"))
                                .set_mode(ChunkMode::Text)
                                .set_environment(environment)
                                .into_function();
                            return match chunk {
                                Ok(chunk) => Ok(MultiValue::from_vec(vec![LuaValue::Function(chunk)])),
                                Err(error) => Ok(MultiValue::from_vec(vec![
                                    LuaValue::Nil, LuaValue::String(lua.create_string(error.to_string())?),
                                ])),
                            };
                        }
                    }
                }
                loader.call::<MultiValue>(MultiValue::from_vec(args))
            })?,
        )?;
    }
    // Errors raised by a Rust callback carry its traceback, so dofile raises
    // the loader's message from Lua, like the standard dofile.
    let dofile: Function = lua
        .load(
            "local loadfile=...; return function(path) \
             local chunk,message=loadfile(path); \
             if not chunk then error(message,0) end; return chunk() end",
        )
        .set_name("=dofile")
        .call(globals.get::<Function>("loadfile")?)?;
    globals.set("dofile", dofile)
}

/// Load a module file found by the Lua searcher as text. A load failure
/// becomes a loader that raises the standard message when require calls it.
pub(super) fn text_module(
    lua: &Lua,
    name: &str,
    path: &mlua::String,
) -> mlua::Result<(Function, mlua::String)> {
    let file = path.to_str()?.to_string();
    let source = std::fs::read(&file).map_err(external)?;
    let indexed = if matches!(lua.globals().raw_get::<LuaValue>("__typeql_index")?, LuaValue::Function(_)) {
        indexed_source(&source)
    } else {
        std::borrow::Cow::Borrowed(source.as_slice())
    };
    let chunk = lua
        .load(indexed.as_ref())
        .set_name(format!("@{file}"))
        .set_mode(ChunkMode::Text)
        .into_function();
    match chunk {
        Ok(chunk) => Ok((chunk, path.clone())),
        Err(error) => {
            let message = match &error {
                mlua::Error::SyntaxError { message, .. } => message.clone(),
                error => error.to_string(),
            };
            let failure = lua
                .load("error(select(2,...),0)")
                .set_name("=require")
                .into_function()?;
            let message = format!("error loading module '{name}' from file '{file}':\n\t{message}");
            Ok((failure, lua.create_string(message)?))
        }
    }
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

#[test]
fn tuple_index_syntax_preserves_plain_lua_assignment_and_nested_reads() {
    let source = b"rows[1][slot] = pair[1][0x2]\nreturn rows[1][slot], pair[1.0], pair[key]";
    let indexed = indexed_source(source);
    assert_eq!(
        indexed.as_ref(),
        b"__typeql_index(rows,1)[slot] = __typeql_index(__typeql_index(pair,1),0x2)\nreturn __typeql_index(rows,1)[slot], pair[1.0], pair[key]"
    );
}
