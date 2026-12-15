//! Only a file loader can confer a project source on a compiled Lua chunk.
use super::*;
use mlua::ChunkMode;
use std::collections::HashSet;

/// Largest model source file. Its text is part of a transport frame.
pub(super) const MODULE_SOURCE_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct Sources {
    library_lua: PathBuf,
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
    pub fn new(lua: &Lua, library_lua: PathBuf) -> mlua::Result<Self> {
        let roots = lua.create_table()?;
        let meta = lua.create_table()?;
        meta.set("__mode", "k")?;
        roots.set_metatable(Some(meta))?;
        Ok(Self {
            library_lua,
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

    fn sdk_file(&self, path: &str) -> bool {
        Path::new(path)
            .strip_prefix(&self.library_lua)
            .is_ok_and(crate::inputs::sdk_path)
    }

    /// A project file chunk loaded by a file loader, never an SDK source.
    pub fn is_project_file(&self, path: &str) -> bool {
        absolute(path)
            .is_ok_and(|path| self.files.borrow().contains(&path) && !self.sdk_file(&path))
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
            .is_some_and(|path| self.sdk_file(&path))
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

    pub fn forget_module(&self, path: &str) {
        if let Ok(path) = absolute(path) {
            self.files.borrow_mut().remove(&path);
        }
    }

    pub fn registered_files(&self) -> usize {
        self.files.borrow().len()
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
        let model = model_environment(lua, &environment)?;
        let indexed = instrument(&source, model, model);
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
            || self.sdk_file(&path)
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
                if self.sdk_file(&path) {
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

fn model_environment(lua: &Lua, env: &Table) -> mlua::Result<bool> {
    match lua.named_registry_value::<Option<Table>>("typeql.environments")? {
        Some(environments) => environments.raw_get(env.clone()),
        None => Ok(false),
    }
}

// The VM's index metamethod receives only a value. Preserve the syntax of
// the key before compiling, while keeping ordinary Lua table indexing and
// source line numbers intact.
pub(super) fn indexed_source(source: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    marked_source(source, false)
}

// Mark the result of a dot read. The VM still performs the lookup and
// every call (including SELF, tail calls and varargs) in its original order.
fn marked_source(source: &[u8], model: bool) -> std::borrow::Cow<'_, [u8]> {
    instrument(source, model, false)
}

// Only saved model chunks have declaration tokens in the file. A dynamic
// load() in a model has its own token stream, unrelated to the caller's.
fn instrument(source: &[u8], model: bool, declarations: bool) -> std::borrow::Cow<'_, [u8]> {
    use std::{borrow::Cow, collections::BTreeMap};
    let dots = model && source.contains(&b'.');
    if !dots && !source.contains(&b'[') && !(declarations && source.contains(&b':')) {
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
    // The marker follows the VM's read, so nested dots are attributed by their
    // own field token even when several identical names occur on one line.
    let tokens = if dots || declarations {
        std::str::from_utf8(source)
            .ok()
            .and_then(typeql_protocol::lua::Tokens::parse)
    } else {
        None
    };
    enum Marker {
        Dot,
        RepeatableDot,
        Index,
        Write,
        Declare,
    }
    #[derive(Default)]
    struct Edit {
        open: Vec<Marker>,
        site: Option<(usize, usize)>,
        close: bool,
        field: Option<usize>,
        repeatable: bool,
        replace: Option<u8>,
        statement: bool,
    }
    let mut edits = BTreeMap::<usize, Edit>::new();
    let mut declaration_end = 0;
    let mut repeatable_end = 0;
    let mut statement = None;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if dots && matches!(
            node.kind(),
            "function_declaration" | "function_definition" | "for_statement"
                | "while_statement" | "repeat_statement"
        ) {
            repeatable_end = repeatable_end.max(node.end_byte());
        }
        if node.kind() == "label_statement" {
            // A backward goto can also revisit fields in the current block.
            if let Some(block) = node.parent() {
                repeatable_end = repeatable_end.max(block.end_byte());
            }
        }
        // A marker starts with '(' and could continue the previous call.
        if matches!(node.kind(), "function_call" | "assignment_statement")
            && node.parent().is_some_and(|p| matches!(p.kind(), "block" | "chunk"))
        {
            statement = Some(node.start_byte());
        }
        if dots && node.kind() == "function_declaration" {
            if let Some(name) = node.child_by_field_name("name") {
                declaration_end = name.end_byte();
            }
        }
        // Wrap only the receiver. Lua still evaluates the receiver, keys,
        // arguments and RHS once, including multiple assignment and varargs.
        if declarations && node.start_byte() >= declaration_end {
            let site = match node.kind() {
                "dot_index_expression" | "bracket_index_expression"
                    if node.parent().is_some_and(|p| p.kind() == "variable_list") =>
                {
                    node.child_by_field_name("field")
                        .map(|field| (Marker::Write, field))
                }
                "method_index_expression"
                    if node.parent().is_some_and(|p| p.kind() == "function_call") =>
                {
                    node.child_by_field_name("method")
                        .filter(|field| &source[field.byte_range()] == b"declare")
                        .map(|field| (Marker::Declare, field))
                }
                _ => None,
            };
            if let Some((kind, table, token, line)) = site.and_then(|(kind, field)| {
                Some((
                    kind,
                    node.child_by_field_name("table")?,
                    tokens.as_ref()?.token_at_start(field.start_byte())?,
                    field.start_position().row + 1,
                ))
            }) {
                let edit = edits.entry(table.start_byte()).or_default();
                edit.statement = statement == Some(table.start_byte());
                edit.open.push(kind);
                edits.entry(table.end_byte()).or_default().site = Some((token, line));
            }
        }
        if dots && node.kind() == "dot_index_expression"
            && node.start_byte() >= declaration_end
            && node.parent().is_none_or(|parent| parent.kind() != "variable_list")
        {
            let edit = edits.entry(node.start_byte()).or_default();
            edit.statement = statement == Some(node.start_byte());
            let repeatable = node.start_byte() < repeatable_end;
            edit.open.push(if repeatable {
                Marker::RepeatableDot
            } else {
                Marker::Dot
            });
            let end = edits.entry(node.end_byte()).or_default();
            end.close = true;
            end.repeatable = repeatable;
            end.field = node.child_by_field_name("field")
                .and_then(|field| tokens.as_ref()?.token_at_start(field.start_byte()));
        }
        if node.kind() == "bracket_index_expression"
            && node.parent().is_none_or(|parent| parent.kind() != "variable_list")
            && node.child_by_field_name("field")
                .filter(|field| field.kind() == "number")
                .and_then(|field| std::str::from_utf8(&source[field.byte_range()]).ok())
                .and_then(integer_token)
                .is_some()
        {
            let edit = edits.entry(node.start_byte()).or_default();
            edit.statement = statement == Some(node.start_byte());
            edit.open.push(Marker::Index);
            for child in node.children(&mut node.walk()) {
                match child.kind() {
                    "[" => edits.entry(child.start_byte()).or_default().replace = Some(b','),
                    "]" => edits.entry(child.start_byte()).or_default().replace = Some(b')'),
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
                for (offset, edit) in edits {
                    output.extend_from_slice(&source[previous..offset]);
                    if edit.close {
                        if let Some(field) = edit.field {
                            output.push(b',');
                            output.extend_from_slice(field.to_string().as_bytes());
                            if edit.repeatable {
                                output.extend_from_slice(b",true");
                            }
                        }
                        output.push(b')');
                        if edit.repeatable {
                            output.push(b')');
                        }
                    }
                    if let Some((token, line)) = edit.site {
                        output.extend_from_slice(format!(",{token},{line})").as_bytes());
                    }
                    if edit.statement {
                        output.push(b';');
                    }
                    // String methods are resolved by Lua independently of
                    // _ENV, without an injected local, upvalue or wrapper around the user chunk.
                    for kind in edit.open {
                        output.extend_from_slice(match kind {
                            Marker::Dot => br#"('')['\0typeql.syntax.dot']("#,
                            // Preserve the caller frame at "return u.x" so the
                            // marker can attest the file even in an exported
                            // factory. The dot read itself has exactly one value.
                            Marker::RepeatableDot => br#"(('')['\0typeql.syntax.dot']("#,
                            Marker::Index => br#"('')['\0typeql.syntax.index']("#,
                            Marker::Write => br#"('')['\0typeql.syntax.write']("#,
                            Marker::Declare => br#"('')['\0typeql.syntax.declare']("#,
                        });
                    }
                    previous = offset;
                    if let Some(replacement) = edit.replace {
                        output.push(replacement);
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
                let model = model_environment(lua, &environment)?;
                let enabled = model
                    || (environment.to_pointer() == lua.globals().to_pointer()
                        && lua.named_registry_value::<bool>("typeql.run")?);
                if let (true, Some(LuaValue::String(text))) = (enabled, args.first()) {
                    if name == "load" {
                        let bytes = text.as_bytes();
                        if let std::borrow::Cow::Owned(indexed) = marked_source(bytes.as_ref(), model) {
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
    let indexed = if lua.named_registry_value::<bool>("typeql.run")? {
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
        br#";('')['\0typeql.syntax.index'](rows,1)[slot] = ('')['\0typeql.syntax.index'](('')['\0typeql.syntax.index'](pair,1),0x2)
return ('')['\0typeql.syntax.index'](rows,1)[slot], pair[1.0], pair[key]"#
    );
}

#[cfg(test)]
fn marker_vm() -> Lua {
    let lua = Lua::new();
    let util: Table = lua.load(include_str!("../../../lua/typeql/util.lua")).eval().unwrap();
    lua.load(r#"
        local util=...
        util.install_syntax_markers({
            dot_read=function(x) return x end,
            index=function(t,i) return t[i] end,
            write_site=function(t) return t end,
            declare_site=function(t) return t end,
        })
    "#).call::<()>(util).unwrap();
    lua
}

#[test]
fn dot_marker_preserves_keyword_boundaries() {
    let lua = marker_vm();
    let marked = marked_source(b"local t={n=42}\nreturn(t).n", true);
    assert_eq!(lua.load(marked.as_ref()).eval::<i32>().unwrap(), 42);
}

#[test]
fn repeatable_dot_keeps_the_single_result_of_a_returned_field() {
    let lua = marker_vm();
    lua.load(r#"
        getmetatable(string).__index['\0typeql.syntax.dot']=function(value,field,repeated)
          assert(math.type(field)=='integer' and repeated)
          return value,'extra'
        end
    "#).exec().unwrap();
    let source = b"local function pick(u) return u.code end return pick({code=42})";
    let marked = marked_source(source, true);
    assert_eq!(
        lua.load(marked.as_ref()).eval::<(i32, Option<String>)>().unwrap(),
        (42, None)
    );
}

#[test]
fn dot_read_marks_only_expressions_and_keeps_lua_call_semantics() {
    let source = br#"
local __tq_read0 = false
local t = {inner = {array = {{n=42}}}}
function t.inner:pass(...) return self, ... end
function t.inner.send(...) return ... end
local count = 0
local function receiver() count=count+1 return t.inner end
function t.inner:declare(...) return self, ... end
local target,n=receiver():declare(42)
assert(target==t.inner and n==42)
receiver().a,receiver()['b']=n,43
assert(t.inner.a==42 and t.inner.b==43 and count==3)
count=0
local function tail(...) return receiver():pass(...) end
local a,b,c,d=tail(1,nil,3)
assert(count==1 and a==t.inner and b==1 and c==nil and d==3)
local f=t.inner.pass
assert(f(a)==a)
t.inner.array[1].n=t.inner.array[1].n+1
assert(t.inner.array[1].n==43)
do
    local _ENV = {obj = a}
    obj.answer = obj.send(7)
end
assert(a.answer==7)
return t.inner.send(1,2,3)
"#;
    let lua = marker_vm();
    let marked = instrument(source, true, true);
    let text = std::str::from_utf8(&marked).unwrap();
    let tokens = typeql_protocol::lua::Tokens::parse(std::str::from_utf8(source).unwrap()).unwrap();
    let f = std::str::from_utf8(source).unwrap().find("t.inner.pass").unwrap();
    let inner = tokens.token_at_start(f + 2).unwrap();
    let pass = tokens.token_at_start(f + 8).unwrap();
    assert!(text.contains(&format!(r#"local f=('')['\0typeql.syntax.dot'](('')['\0typeql.syntax.dot'](t.inner,{inner}).pass,{pass})"#)), "{text}");
    assert_eq!(text.lines().count(), std::str::from_utf8(source).unwrap().lines().count());
    assert_eq!(lua.load(text).eval::<(i32,i32,i32)>().unwrap(), (1,2,3));
}

#[test]
fn cli_load_marks_only_literal_reads_in_its_own_environment() {
    let lua = marker_vm();
    text_only_loaders(&lua).unwrap();
    lua.set_named_registry_value("typeql.run", true).unwrap();
    lua.load(r#"
        local mt=getmetatable(string)
        mt.__index['\0typeql.syntax.index']=function() return 99 end
        local source='local t={42} local i=1 return t[1],t[i]'
        local a,b=assert(load(source))()
        assert(a==99 and b==42)
        local env=setmetatable({__typeql_index=function() return 7 end},{__typeql_model=true})
        a,b=assert(load(source,'external','t',env))()
        assert(a==42 and b==42)
    "#).exec().unwrap();
    let dynamic = b"local t={42} local i=1 return t[i]";
    assert!(matches!(indexed_source(dynamic), std::borrow::Cow::Borrowed(_)));
}

#[test]
fn dynamic_model_load_marks_dots_only_for_registered_environments() {
    let lua = marker_vm();
    text_only_loaders(&lua).unwrap();
    let environments = lua.create_table().unwrap();
    let env = lua.create_table().unwrap();
    environments.raw_set(env.clone(), lua.create_table().unwrap()).unwrap();
    lua.set_named_registry_value("typeql.environments", environments).unwrap();
    lua.load(r#"
        local model=...
        getmetatable(string).__index['\0typeql.syntax.dot']=function() return 73 end
        local source='local _ENV={} local t={n=42} return t.n'
        assert(assert(load(source,'model','t',model))()==73)
        local fake=setmetatable({},{__typeql_model=true})
        assert(assert(load(source,'external','t',fake))()==42)
    "#).call::<()>(env).unwrap();
}
