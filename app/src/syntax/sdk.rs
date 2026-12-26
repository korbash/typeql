//! Callable navigation is a fact of saved SDK syntax, never a Lua invocation.
//! Only explicit exports and literal require aliases are followed. Dynamic
//! exports and calls remain unknown; this does not introduce metric visibility.
use super::*;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use typeql_core::CoreError;

pub(crate) struct SdkIndex {
    library: PathBuf,
    revision: Option<BTreeMap<PathBuf, Option<String>>>,
    callables: Vec<SdkCallable>,
    exports: Vec<String>,
}

impl SdkIndex {
    pub(crate) fn initial(library: &Path) -> Arc<Self> {
        Arc::new(Self::build(library, None, None))
    }

    pub(crate) fn updated(
        library: &Path,
        snapshot: &crate::inputs::Snapshot,
        previous: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>, CoreError> {
        let lua = library.join("lua");
        let files = snapshot
            .files
            .iter()
            .filter(|(path, _)| path.starts_with(&lua));
        let revision = Some(
            files
                .clone()
                .map(|(path, file)| (path.clone(), file.hash.clone()))
                .collect(),
        );
        if let Some(previous) =
            previous.filter(|index| index.library == library && index.revision == revision)
        {
            return Ok(previous.clone());
        }
        let index = Self::build(library, Some(snapshot), revision);
        for (path, file) in files {
            if !file.unchanged(path) {
                return Err(CoreError::InputConflict(format!(
                    "SDK source changed while indexing {}",
                    path.display()
                )));
            }
        }
        Ok(Arc::new(index))
    }

    fn build(
        library: &Path,
        snapshot: Option<&crate::inputs::Snapshot>,
        revision: Option<BTreeMap<PathBuf, Option<String>>>,
    ) -> Self {
        let sources = ModuleSources {
            library,
            snapshot,
            modules: RefCell::default(),
        };
        let (callables, exports) = entries(&sources);
        Self {
            library: library.to_owned(),
            revision,
            callables,
            exports,
        }
    }

    pub(crate) fn entries(&self) -> (Vec<SdkCallable>, Vec<String>) {
        (self.callables.clone(), self.exports.clone())
    }
}

struct ModuleSyntax {
    path: PathBuf,
    source: String,
    tree: Tree,
}

struct ModuleSources<'a> {
    library: &'a Path,
    snapshot: Option<&'a crate::inputs::Snapshot>,
    modules: RefCell<BTreeMap<String, Option<Rc<ModuleSyntax>>>>,
}

impl ModuleSources<'_> {
    fn module(&self, name: &str) -> Option<Rc<ModuleSyntax>> {
        if let Some(saved) = self.modules.borrow().get(name) {
            return saved.clone();
        }
        let parsed = self.read_module(name).map(Rc::new);
        self.modules
            .borrow_mut()
            .insert(name.into(), parsed.clone());
        parsed
    }

    fn read_module(&self, name: &str) -> Option<ModuleSyntax> {
        let path = module_paths(self.library, name)?.into_iter().find(|path| {
            self.snapshot
                .map_or_else(|| path.is_file(), |snapshot| snapshot.hash(path).is_some())
        })?;
        let source = std::fs::read_to_string(&path).ok()?;
        let tree = parse(&source).ok()?;
        Some(ModuleSyntax { path, source, tree })
    }
}

fn string(source: &str, node: Node<'_>) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let value = text(source, node);
    let quote = value.chars().next()?;
    let value = value.strip_prefix(quote)?.strip_suffix(quote)?;
    (!value.contains(['\\', '\n', '\r'])).then(|| value.into())
}
fn required(source: &str, node: Node<'_>) -> Option<String> {
    if node.kind() != "function_call"
        || text(source, node.child_by_field_name("name")?) != "require"
    {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    if args.named_child_count() != 1 {
        return None;
    }
    string(source, args.named_child(0)?)
}
fn module_paths(library: &Path, module: &str) -> Option<[PathBuf; 2]> {
    if module
        .split('.')
        .any(|part| part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return None;
    }
    let base = library.join("lua").join(module.replace('.', "/"));
    Some([base.with_extension("lua"), base.join("init.lua")])
}
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct CallableSyntax {
    parameters: Vec<String>,
    vararg: bool,
    fallbacks: BTreeMap<String, bool>,
    #[serde(skip)]
    description: Option<String>,
}

fn fallback(source: &str, statement: Node<'_>) -> Option<String> {
    if statement.kind() != "assignment_statement" {
        return None;
    }
    let (variables, values) = assignment_parts(statement)?;
    if variables.named_child_count() != 1 || values.named_child_count() != 1 {
        return None;
    }
    let name = variables.named_child(0)?;
    let value = values.named_child(0)?;
    let or = |value: Node<'_>| {
        value.kind() == "binary_expression"
            && value
                .child_by_field_name("operator")
                .is_some_and(|op| op.kind() == "or")
    };
    if name.kind() != "identifier" || !or(value) {
        return None;
    }
    let mut previous = value.child_by_field_name("left")?;
    while or(previous) {
        previous = previous.child_by_field_name("left")?;
    }
    (previous.kind() == "identifier" && text(source, name) == text(source, previous))
        .then(|| text(source, name))
}

fn preceding_docs(source: &str, node: Node<'_>) -> Option<String> {
    let mut docs = source[..node.start_byte()]
        .lines()
        .rev()
        .skip_while(|line| line.trim().is_empty())
        .take_while(|line| line.trim_start().starts_with("---"))
        .map(|line| line.trim_start().trim_start_matches('-').trim_start())
        .collect::<Vec<_>>();
    docs.reverse();
    (!docs.is_empty()).then(|| docs.join("\n"))
}

fn callable_syntax(source: &str, node: Node<'_>) -> Option<CallableSyntax> {
    let params = node.child_by_field_name("parameters")?;
    let mut parameters = named_children(params)
        .into_iter()
        .filter(|n| n.kind() == "identifier")
        .map(|n| text(source, n))
        .collect::<Vec<_>>();
    if node
        .child_by_field_name("name")
        .is_some_and(|name| name.kind() == "method_index_expression")
    {
        parameters.insert(0, "self".into());
    }
    let variadic = named_children(params)
        .iter()
        .any(|n| n.kind() == "vararg_expression");
    let fallbacks = node
        .child_by_field_name("body")
        .into_iter()
        .flat_map(named_children)
        .filter_map(|statement| fallback(source, statement))
        .filter(|name| parameters.contains(name))
        .map(|name| (name, true))
        .collect();
    Some(CallableSyntax {
        parameters,
        vararg: variadic,
        fallbacks,
        description: preceding_docs(source, node),
    })
}

pub(crate) fn saved_callable(source: &str, line: usize, last: usize) -> Option<CallableSyntax> {
    fn collect<'tree>(node: Node<'tree>, line: usize, last: usize, matches: &mut Vec<Node<'tree>>) {
        let start = node.start_position().row + 1;
        let end = node.end_position().row + 1;
        if start > line || end < last {
            return;
        }
        if start == line
            && end == last
            && matches!(node.kind(), "function_declaration" | "function_definition")
        {
            matches.push(node);
        }
        for child in named_children(node) {
            collect(child, line, last, matches);
        }
    }
    let tree = parse(source).ok()?;
    let mut candidates = Vec::new();
    collect(tree.root_node(), line, last, &mut candidates);
    let mut signatures = candidates
        .into_iter()
        .filter_map(|node| callable_syntax(source, node));
    let first = signatures.next()?;
    signatures.all(|other| other == first).then_some(first)
}

fn callable(source: &str, node: Node<'_>, path: &Path, name: &str) -> Option<SdkCallable> {
    let signature = callable_syntax(source, node)?;
    Some(SdkCallable {
        name: name.into(),
        parameters: signature.parameters,
        variadic: signature.vararg,
        path: crate::platform::normalized(path),
        line: node.start_position().row + 1,
        description: signature.description,
    })
}

fn exported_field(source: &str, node: Node<'_>) -> Option<String> {
    let table = node.child_by_field_name("table")?;
    (node.kind() == "dot_index_expression" && text(source, table) == "M")
        .then_some(node.child_by_field_name("field")?)
        .map(|field| text(source, field))
}

fn resolve(
    sources: &ModuleSources<'_>,
    module: &str,
    name: &str,
    depth: usize,
) -> Option<SdkCallable> {
    if depth > 16 {
        return None;
    }
    let module_syntax = sources.module(module)?;
    let ModuleSyntax { path, source, tree } = module_syntax.as_ref();
    let mut imports = std::collections::BTreeMap::new();
    let mut exports = std::collections::BTreeMap::new();
    for statement in named_children(tree.root_node()) {
        if statement.kind() == "function_declaration" {
            if let Some(target) = statement.child_by_field_name("name") {
                if text(source, target) == format!("M.{name}") {
                    return callable(source, statement, path, name);
                }
            }
        }
        let assignment = if statement.kind() == "variable_declaration" {
            named_children(statement)
                .into_iter()
                .find(|n| n.kind() == "assignment_statement")
        } else if statement.kind() == "assignment_statement" {
            Some(statement)
        } else {
            None
        };
        let Some(assignment) = assignment else {
            continue;
        };
        let Some((variables, values)) = assignment_parts(assignment) else {
            continue;
        };
        for (variable, value) in named_children(variables)
            .into_iter()
            .zip(named_children(values))
        {
            let key = text(source, variable);
            if let Some(module) = required(source, value) {
                imports.insert(key.clone(), module);
            }
            if key == format!("M.{name}") {
                exports.insert(name.to_owned(), value);
            }
            if key == "M" && value.kind() == "table_constructor" {
                for field in named_children(value)
                    .into_iter()
                    .filter(|n| n.kind() == "field")
                {
                    if let (Some(key), Some(value)) = (
                        field.child_by_field_name("name"),
                        field.child_by_field_name("value"),
                    ) {
                        exports.insert(text(source, key), value);
                    }
                }
            }
        }
    }
    let value = *exports.get(name)?;
    if value.kind() == "function_definition" {
        return callable(source, value, path, name);
    }
    if value.kind() == "function_call" {
        let factory = value.child_by_field_name("name")?;
        let native = factory.child_by_field_name("table").and_then(|receiver| {
            required(source, receiver).or_else(|| imports.get(&text(source, receiver)).cloned())
        });
        let wrapper = text(source, factory.child_by_field_name("field")?);
        if factory.kind() == "dot_index_expression"
            && native.as_deref() == Some("typeql.native")
            && ["file_use", "file_default", "file_context", "file_access"]
                .contains(&wrapper.as_str())
        {
            let args = value.child_by_field_name("arguments")?;
            // The second argument names the API in native diagnostics.
            if args.named_child_count() == 2 && args.named_child(1)?.kind() == "string" {
                let mut descriptor = callable(source, args.named_child(0)?, path, name)?;
                // Public docs precede the export, outside the native wrapper.
                if let Some(export) = ancestor_of_kind(value, "assignment_statement") {
                    descriptor.description =
                        preceding_docs(source, export).or(descriptor.description);
                }
                // Native file access wrappers inject the path; it is not a
                // public argument and does not require inspecting a closure.
                let injected: &[&str] = if wrapper == "file_default" {
                    &["path", "top_level"]
                } else {
                    &["path"]
                };
                if !descriptor
                    .parameters
                    .iter()
                    .map(String::as_str)
                    .take(injected.len())
                    .eq(injected.iter().copied())
                {
                    return None;
                }
                descriptor.parameters.drain(..injected.len());
                // The address wrapper consumes the public suffix before calling Lua.
                if wrapper == "file_context" {
                    descriptor.parameters.insert(0, "name".into());
                }
                return Some(descriptor);
            }
        }
    }
    if value.kind() != "dot_index_expression" {
        return None;
    }
    let receiver = value.child_by_field_name("table")?;
    let field = text(source, value.child_by_field_name("field")?);
    if text(source, receiver) == "M" {
        let mut result = resolve(sources, module, &field, depth + 1)?;
        result.name = name.into();
        return Some(result);
    }
    let module =
        required(source, receiver).or_else(|| imports.get(&text(source, receiver)).cloned())?;
    let mut result = resolve(sources, &module, &field, depth + 1)?;
    result.name = name.into();
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callable_defaults_come_from_top_level_assignments_only() {
        let source = "-- callback\nreturn function(actual, nested, mentioned, shadowed, ...)\n  actual = actual or compute()\n  if true then nested = nested or 3 end\n  local prose = 'mentioned = mentioned or 4'\n  local shadowed = shadowed or 5\n  return prose\nend";
        let signature = saved_callable(source, 2, 8).unwrap();
        assert_eq!(
            signature.parameters,
            ["actual", "nested", "mentioned", "shadowed"]
        );
        assert_eq!(
            signature.fallbacks,
            BTreeMap::from([("actual".into(), true)])
        );
        assert!(signature.vararg);
    }

    #[test]
    fn sdk_index_exposes_native_wrappers_with_their_public_arguments() {
        let library = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let (callables, exports) = SdkIndex::initial(library).entries();
        for (name, parameters) in [("catalog", ["options"]), ("file_namespace", ["name"])] {
            assert!(exports.iter().any(|export| export == name), "{name}");
            let entry = callables
                .iter()
                .find(|callable| callable.name == name)
                .unwrap();
            assert_eq!(entry.parameters, parameters, "{name}");
        }
    }
}
fn entries(sources: &ModuleSources<'_>) -> (Vec<SdkCallable>, Vec<String>) {
    let Some(module) = sources.module("typeql") else {
        return (vec![], vec![]);
    };
    let ModuleSyntax { path, source, tree } = module.as_ref();
    let mut names = BTreeSet::new();
    for statement in named_children(tree.root_node()) {
        if statement.kind() == "function_declaration" {
            if let Some(name) = statement
                .child_by_field_name("name")
                .map(|n| text(source, n))
                .and_then(|s| s.strip_prefix("M.").map(str::to_owned))
            {
                names.insert(name);
            }
        }
        if statement.kind() == "variable_declaration" {
            for assignment in named_children(statement)
                .into_iter()
                .filter(|n| n.kind() == "assignment_statement")
            {
                if let Some((variables, values)) = assignment_parts(assignment) {
                    for (variable, value) in named_children(variables)
                        .into_iter()
                        .zip(named_children(values))
                    {
                        if text(source, variable) == "M" && value.kind() == "table_constructor" {
                            for field in named_children(value) {
                                if let Some(key) = field.child_by_field_name("name") {
                                    names.insert(text(source, key));
                                }
                            }
                        }
                    }
                }
            }
        }
        if statement.kind() == "assignment_statement" {
            if let Some((variables, _)) = assignment_parts(statement) {
                names.extend(
                    named_children(variables)
                        .into_iter()
                        .filter_map(|node| exported_field(source, node)),
                );
            }
        }
    }
    let mut result = names
        .iter()
        .filter_map(|name| resolve(sources, "typeql", name, 0))
        .collect::<Vec<_>>();
    // SDK helpers generated over a literal string list have an exact callable
    // source too. Recognize only direct keys and the literal lower-name form;
    // no user control flow, callback or semantic result is evaluated.
    for statement in named_children(tree.root_node())
        .into_iter()
        .filter(|n| n.kind() == "for_statement")
    {
        let Some(clause) = statement
            .child_by_field_name("clause")
            .filter(|n| n.kind() == "for_generic_clause")
        else {
            continue;
        };
        let children = named_children(clause);
        let Some(variable) = children
            .iter()
            .find(|n| n.kind() == "variable_list")
            .and_then(|n| n.named_child(1))
        else {
            continue;
        };
        let variable = text(source, variable);
        let Some(call) = children
            .iter()
            .find(|n| n.kind() == "expression_list")
            .and_then(|n| n.named_child(0))
            .filter(|n| n.kind() == "function_call")
        else {
            continue;
        };
        if call
            .child_by_field_name("name")
            .is_none_or(|n| text(source, n) != "ipairs")
        {
            continue;
        }
        let Some(table) = call
            .child_by_field_name("arguments")
            .and_then(|n| n.named_child(0))
            .filter(|n| n.kind() == "table_constructor")
        else {
            continue;
        };
        let values = named_children(table)
            .into_iter()
            .map(|field| {
                field
                    .child_by_field_name("value")
                    .and_then(|n| string(source, n))
            })
            .collect::<Option<Vec<_>>>();
        let Some(values) = values else { continue };
        for assignment in statement
            .child_by_field_name("body")
            .into_iter()
            .flat_map(named_children)
            .filter(|n| n.kind() == "assignment_statement")
        {
            let Some((variables, expressions)) = assignment_parts(assignment) else {
                continue;
            };
            let (Some(target), Some(function)) =
                (variables.named_child(0), expressions.named_child(0))
            else {
                continue;
            };
            if target.kind() != "bracket_index_expression"
                || target
                    .child_by_field_name("table")
                    .is_none_or(|n| text(source, n) != "M")
            {
                continue;
            }
            let Some(key) = target.child_by_field_name("field").map(|n| text(source, n)) else {
                continue;
            };
            for value in &values {
                let name = if key == variable {
                    value.clone()
                } else if key == format!("{variable}:lower()") {
                    value.to_lowercase()
                } else {
                    continue;
                };
                names.insert(name.clone());
                if function.kind() == "function_definition" {
                    if let Some(descriptor) = callable(source, function, path, &name) {
                        result.push(descriptor);
                    }
                }
            }
        }
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    (result, names.into_iter().collect())
}
