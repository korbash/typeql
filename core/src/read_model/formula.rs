//! Presentation follows the choices already in the published graph. No name
//! ranking or Lua evaluation. The optional source is a separate, verbatim view.
use super::{ExpressionView, PublishedModel};
use crate::{
    explorer::model::{Document, FormulaView, Link, LinkKind, PresentedFormula, SourceCode},
    formula::Operator,
    lua_boundary::SetOperator,
    semantic_plan::{subject, values::StaticType},
    storage::{
        cell_operation::{Argument, Member, Method, Operation, TableKey},
        CellFormula, CellId, CellInput, CellName, CellNameKey, DeclarationLocation, Store,
    },
    CoreError,
};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

const MAX_BYTES: usize = 16 * 1024;
const MAX_STEPS: usize = 512;
const MAX_DEPTH: usize = 40;

pub(super) fn present(
    store: &Store,
    candidate: &CellName,
    namespace: &str,
    view: FormulaView,
    doc: &mut Document,
) -> Result<(), CoreError> {
    doc.formula = render(store, candidate.cell, namespace, view, MAX_BYTES)?;
    if view == FormulaView::Source {
        if let Some(place) = candidate.metadata.definition() {
            if let Some(source) = store.saved_source_text(&place.path)? {
                doc.source_code = statement(&source, place, candidate.metadata.definition_token());
            }
        }
    }
    Ok(())
}

// A token identifies the executed declaration inside nested statements.
// The snippet still covers whole lines, so omit shared boundary lines.
fn statement(
    source: &str,
    place: &DeclarationLocation,
    token: Option<usize>,
) -> Option<SourceCode> {
    let line = usize::try_from(place.line).ok()?;
    let byte = match token {
        Some(index) => {
            let start = typeql_protocol::lua::Tokens::parse(source)?
                .spans
                .get(index)?
                .0;
            if source.get(..start)?.matches('\n').count() + 1 != line {
                return None;
            }
            Some(start)
        }
        None => None,
    };
    let statements = typeql_protocol::lua::statements(source)?;
    let mut candidates = statements
        .iter()
        .filter(|s| s.name.is_none() && source.get(s.start..s.end) != Some(";"));
    let selected = candidates
        .clone()
        .filter(|s| s.first_line <= line && line <= s.last_line)
        .filter(|s| byte.is_none_or(|b| s.start <= b && b < s.end))
        .min_by_key(|s| s.end - s.start)?;
    // A neighbouring statement can also share the first or last line of
    // a multiline declaration, even if its anchor is on a different line.
    if candidates.any(|s| {
        (s.last_line == selected.first_line && s.end <= selected.start)
            || (s.first_line == selected.last_line && s.start >= selected.end)
    }) {
        return None;
    }
    // The browser counts UTF-16 columns from the beginning of each line.
    // Keep indentation, comments and embedded CRLF exactly as saved. Omit
    // only the final line separator, just as the snippet check in web/code.
    let start = source
        .get(..selected.start)?
        .rfind('\n')
        .map_or(0, |i| i + 1);
    let end = source
        .get(selected.end..)?
        .find('\n')
        .map_or(source.len(), |i| selected.end + i);
    let mut code = source.get(start..end)?;
    if end < source.len() {
        code = code.strip_suffix('\r').unwrap_or(code);
    }
    if code.len() > MAX_BYTES {
        return None;
    }
    Some(SourceCode {
        path: place.path.clone(),
        line: selected.first_line,
        focus_line: line,
        code: code.to_owned(),
    })
}

impl PublishedModel {
    /// Only hover needs the definition of the selected metric. Completion
    /// and definition never traverse formulas for the candidate list.
    pub fn present_formula(&self, view: &mut ExpressionView) -> Result<(), CoreError> {
        let ExpressionView::Metric(metric) = view else {
            return Ok(());
        };
        let Some(declaration) = &mut metric.declaration else {
            return Ok(());
        };
        let binding = &declaration.binding;
        let store = self.reader()?;
        // A shared definition carries no lexical spellings. Recover the
        // reader by this exact declaration, never by reverse alias search.
        let definition = binding.cell.parse()?;
        let reader = if let Some(address) = binding.saved_address() {
            let key = super::saved_name_key(&address)?;
            let Some(name) = store.published_name(&key)?
                .filter(|name| store.definition_id(name.cell) == definition) else {
                return Ok(());
            };
            name.cell
        } else {
            definition
        };
        declaration.formula = render(
            &store,
            reader,
            &binding.namespace,
            FormulaView::Compact,
            1024,
        )?
        .map(|formula| formula.code);
        Ok(())
    }
}

fn render(
    store: &Store,
    root: CellId,
    namespace: &str,
    view: FormulaView,
    limit: usize,
) -> Result<Option<PresentedFormula>, CoreError> {
    let Some(cell) = store.cell(&root) else {
        return Ok(None);
    };
    // Nominal roots and source properties have a declaration, not a computed body.
    if matches!(
        cell.formula.operation,
        Operation::Dimension { .. } | Operation::SourceField { .. }
    ) {
        return Ok(None);
    }
    let mut printer = Printer {
        store,
        namespace,
        expanded: view == FormulaView::Expanded,
        memo: HashMap::new(),
        links: Vec::new(),
        linked: BTreeSet::new(),
        pending: VecDeque::new(),
        queued: HashSet::new(),
        remaining: MAX_STEPS,
        bytes: limit * 12,
        truncated: false,
    };
    let mut code = printer.cell(root, 0)?.text;
    if code == "…" {
        return Ok(None);
    }
    // A definition keeps its own domain. Inlining User.fullName under
    // Deal.buyer would change the receiver and duplicate shared computations.
    let mut definitions = HashMap::<CellId, String>::new();
    while let Some((id, suffix)) = printer.pending.pop_front() {
        if code.len() >= limit || printer.remaining == 0 {
            printer.truncated = true;
            break;
        }
        let cell = store.require_cell(&id)?;
        let Some(CellInput::Cell(domain)) = cell.formula.inputs.first() else {
            continue;
        };
        let lhs = printer.cell(*domain, 0)?.nested(POSTFIX) + &suffix;
        // Keep every visible spelling, but print a shared body only once.
        if let Some(first) = definitions.get(&id) {
            code.push_str(&format!("\n{lhs} = {first}"));
        } else {
            let body = printer.cell(id, 0)?.text;
            code.push_str(&format!("\n{lhs} = {body}"));
            definitions.insert(id, lhs);
        }
    }
    if code.len() > limit || (printer.truncated && code.len() > limit - '…'.len_utf8()) {
        code.truncate(code.floor_char_boundary(limit - '…'.len_utf8()));
        printer.truncated = true;
    }
    if printer.truncated && !code.ends_with('…') {
        code.push('…');
    }
    Ok(Some(PresentedFormula {
        code,
        language: "TypeQL".into(),
        dependencies: printer.links,
        truncated: printer.truncated,
    }))
}

struct Printer<'a> {
    store: &'a Store,
    namespace: &'a str,
    expanded: bool,
    memo: HashMap<CellId, Expression>,
    links: Vec<Link>,
    linked: BTreeSet<CellNameKey>,
    pending: VecDeque<(CellId, String)>,
    queued: HashSet<(CellId, String)>,
    remaining: usize,
    bytes: usize,
    truncated: bool,
}

const POSTFIX: u8 = 10;
#[derive(Clone)]
struct Expression {
    text: String,
    precedence: u8,
}

impl Expression {
    fn atom(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            precedence: POSTFIX,
        }
    }
    fn nested(self, minimum: u8) -> String {
        if self.precedence < minimum {
            format!("({})", self.text)
        } else {
            self.text
        }
    }
}

fn precedence(op: Operator) -> u8 {
    match op {
        Operator::Or => 1,
        Operator::And => 2,
        Operator::Equal
        | Operator::NotEqual
        | Operator::Less
        | Operator::LessEqual
        | Operator::Greater
        | Operator::GreaterEqual => 3,
        Operator::Concat => 6,
        Operator::Add | Operator::Subtract => 7,
        Operator::Multiply | Operator::Divide | Operator::Modulo => 8,
        Operator::Not => 9,
    }
}

impl Printer<'_> {
    fn elide(&mut self) -> Expression {
        self.truncated = true;
        Expression::atom("…")
    }

    fn step(&mut self, depth: usize) -> bool {
        if depth > MAX_DEPTH || self.remaining == 0 || self.bytes == 0 {
            self.remaining = 0;
            self.truncated = true;
            false
        } else {
            self.remaining -= 1;
            true
        }
    }

    fn cell(&mut self, id: CellId, depth: usize) -> Result<Expression, CoreError> {
        if !self.step(depth) {
            return Ok(self.elide());
        }
        if let Some(expr) = self.memo.get(&id) {
            self.bytes = self.bytes.saturating_sub(expr.text.len());
            return Ok(expr.clone());
        }
        let cell = self.store.require_cell(&id)?;
        let mut expr = self.recipe(id, &cell.formula, &cell.result.r#type, depth + 1)?;
        // Memoization avoids repeated graph walks. Separately cap the bytes
        // copied during formatting: even a tiny diamond DAG can print 2^n terms.
        if expr.text.len() > MAX_BYTES {
            expr.text
                .truncate(expr.text.floor_char_boundary(MAX_BYTES - '…'.len_utf8()));
            expr.text.push('…');
            self.truncated = true;
        }
        self.bytes = self.bytes.saturating_sub(expr.text.len());
        self.memo.insert(id, expr.clone());
        Ok(expr)
    }

    fn input(
        &mut self,
        f: &CellFormula,
        index: usize,
        depth: usize,
    ) -> Result<Expression, CoreError> {
        match f.inputs.get(index) {
            Some(CellInput::Cell(id)) => self.cell(*id, depth),
            _ => Ok(self.elide()),
        }
    }

    fn object(&self, namespace: &str, name: &str) -> String {
        if namespace == self.namespace || namespace.is_empty() {
            name.into()
        } else if namespace == "@sdk" {
            format!("tq.{name}")
        } else {
            format!("{namespace}.{name}")
        }
    }

    fn key_suffix(&self, formula: &CellFormula) -> Result<&'static str, CoreError> {
        let value = self.store.require_result(&formula.id()?)?;
        let StaticType::Metric(metric) = value.r#type else {return Ok(".id.key")};
        let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let key = metric.result.without_null(&null)?;
        Ok(if key.is_unit_carrier() || key.has_product_type() {".id.key"} else {".id.key[1]"})
    }

    fn history_read(&self, formula:&CellFormula, receiver:&str) -> Result<Option<String>, CoreError> {
        let Some((_, owner, name))=crate::history::structural_input(formula.id()?, &mut self.store.fetch())? else { return Ok(None) };
        if name != "id" {
            return Ok(Some(format!("{receiver}.{name}")));
        }
        let source=self.store.require_cell(&owner)?;
        if matches!(source.formula.operation,Operation::HistoryBatch) {
            return Ok(Some(format!("{receiver}.batch_id")));
        }
        let suffix=self.key_suffix(formula)?;
        let state=crate::history::domain(owner,&mut self.store.fetch())?.is_some_and(|d|
            matches!(d.kind,crate::history::Kind::History | crate::history::Kind::Branch(_) | crate::history::Kind::Filtered));
        let path=if state {".key"} else {""};
        Ok(Some(format!("{receiver}{path}{suffix}")))
    }

    fn member(
        &mut self,
        f: &CellFormula,
        member: &Member,
        depth: usize,
    ) -> Result<Expression, CoreError> {
        let receiver = self.input(f, 0, depth)?.nested(POSTFIX);
        let Some(name) = member.name.as_deref() else {
            if let Some(text)=self.history_read(f,&receiver)? {return Ok(Expression::atom(text));}
            return Ok(self.elide());
        };
        if matches!(name, "@key" | "@key[1]" | "@key.whole") {
            return Ok(Expression::atom(format!("{receiver}{}", self.key_suffix(f)?)));
        }
        if member.projection {
            return Ok(Expression::atom(format!("{receiver}{}", projection(name))));
        }
        if matches!(f.operation, Operation::PiecewiseMember(_)) {
            return Ok(Expression::atom(format!("{receiver}.{name}")));
        }
        let Some((_, selected)) = subject::member_inputs(f, &mut self.store.fetch())? else {
            return Ok(self.elide());
        };
        let suffix = match self.store.selected_member_name(f, &selected)? {
            Some((key, declaration)) => self.metric_suffix(
                &receiver,
                name,
                member.scope.as_ref().is_some_and(|scope| scope.qualified),
                key,
                declaration,
            ),
            None => format!(".{name}"),
        };
        if self.expanded
            && matches!(
                self.store.require_cell(&selected)?.formula.operation,
                Operation::Formula { .. }
            )
            && self.queued.insert((selected, suffix.clone()))
        {
            self.pending.push_back((selected, suffix.clone()));
        }
        Ok(Expression::atom(format!("{receiver}{suffix}")))
    }

    fn metric_suffix(
        &mut self,
        receiver: &str,
        name: &str,
        qualified: bool,
        key: CellNameKey,
        declaration: CellName,
    ) -> String {
        let descriptor =
            super::binding_descriptor(self.store, &key, &declaration.cell, name, &declaration.metadata, None);
        // Expanded definitions can come from files that rename different
        // exports to the same spelling. Their local aliases are not shared.
        let suffix = if qualified
            || (descriptor.namespace != self.namespace
                && (self.expanded || descriptor.exported_name == name))
        {
            format!(
                ":with_namespace({}).{}",
                descriptor.namespace, descriptor.exported_name
            )
        } else if self.expanded {
            format!(".{}", descriptor.exported_name)
        } else {
            format!(".{name}")
        };
        if self.linked.insert(key) {
            self.links.push(Link {
                name: format!("{receiver}{suffix}"),
                kind: Some(LinkKind::Metric),
                saved: descriptor.saved_address(),
                semantic_id: Some(descriptor.cell),
                namespace: Some(descriptor.namespace),
                definition: descriptor.definition.map(Into::into),
                ..Link::default()
            });
        }
        suffix
    }

    fn argument(
        &mut self,
        f: &CellFormula,
        arg: &Argument,
        depth: usize,
    ) -> Result<String, CoreError> {
        if !self.step(depth) {
            return Ok("…".into());
        }
        Ok(match arg {
            Argument::Input(i) | Argument::Dimension(i) => self.input(f, *i, depth)?.text,
            Argument::Scalar(value) => value.to_string(),
            Argument::Table(fields) => {
                let mut entries = Vec::new();
                for (key, value) in fields {
                    if self.remaining == 0 {
                        self.truncated = true;
                        break;
                    }
                    let value = self.argument(f, value, depth + 1)?;
                    entries.push(match key {
                        TableKey::Index(i) if *i == entries.len() + 1 => value,
                        TableKey::Index(i) => format!("[{i}] = {value}"),
                        TableKey::Name(key) | TableKey::Other(key) => format!("{key} = {value}"),
                    });
                }
                format!("{{{}}}", entries.join(", "))
            }
        })
    }

    fn recipe(
        &mut self,
        id: CellId,
        f: &CellFormula,
        dtype: &StaticType,
        depth: usize,
    ) -> Result<Expression, CoreError> {
        use Operation::*;
        let text = match &f.operation {
            Formula { .. } | LiftLiteral => return self.input(f, 1, depth),
            Refine(_) | PreparedFields(_) | CheckFieldDestination { .. } => {
                return self.input(f, 0, depth)
            }
            Dimension { declaration } => self.object(&declaration.namespace, &declaration.name),
            NamedValue { key, .. } => match key.member() {
                Some((namespace, name)) => self.object(&namespace.to_string(), name),
                None => return self.input(f, 0, depth),
            },
            Set(_) => match dtype {
                StaticType::Set(dtype) => dtype.presentation()?,
                _ => return Ok(self.elide()),
            },
            Literal(value) => value.to_string(),
            TypedLiteral {
                value, duration, ..
            } => {
                let dtype = self.input(f, 0, depth)?.text;
                if *duration {
                    format!("tq.{}({value})", dtype.to_lowercase())
                } else {
                    format!("tq.value({dtype}, {value})")
                }
            }
            Unit => "tq.unit".into(),
            Member(member) | PiecewiseMember(member) => return self.member(f, member, depth),
            HistoryProjection(_) => {
                let receiver = self.input(f,0,depth)?.nested(POSTFIX);
                let Some(text)=self.history_read(f,&receiver)? else {return Ok(self.elide())};
                text
            }
            SourceField { key, .. } if key.name == crate::semantic_plan::identity::BASE_KEY_FIELD => {
                let receiver = self.input(f, 0, depth)?.nested(POSTFIX);
                format!("{receiver}{}", self.key_suffix(f)?)
            }
            SourceField { key, .. } => {
                // A local holding the result of :declare points directly to
                // the source cell. Its own key identifies the chosen field.
                let field = key.name_key();
                let Some(declaration) = self.store.cell_get_name(&field)?.filter(|d| d.cell == id)
                else {
                    return Ok(self.elide());
                };
                let receiver = self.input(f, 0, depth)?.nested(POSTFIX);
                let suffix = self.metric_suffix(&receiver, &key.name, false, field, declaration);
                format!("{receiver}{suffix}")
            }
            PreparedProjection(path) => {
                let mut base = self.input(f, 0, depth)?.nested(POSTFIX);
                for role in path {
                    base.push_str(&projection(role));
                }
                base
            }
            Binary { operator, operands } => {
                let p = precedence(*operator);
                let mut input = 0;
                let mut values = Vec::new();
                for (index, operand) in operands.iter().enumerate() {
                    let child = if let Some(value) = operand {
                        Expression::atom(value.to_string())
                    } else {
                        input += 1;
                        self.input(f, input - 1, depth)?
                    };
                    let needs_group = *operator == Operator::Concat && index == 0
                        || *operator != Operator::Concat && index == 1;
                    values.push(child.nested(p + u8::from(needs_group)));
                }
                let op = if *operator == Operator::Concat {
                    ".."
                } else {
                    operator.as_str()
                };
                return Ok(Expression {
                    text: values.join(&format!(" {op} ")),
                    precedence: p,
                });
            }
            Unary(op) => {
                return Ok(Expression {
                    text: format!(
                        "{}{}",
                        op.as_str(),
                        self.input(f, 0, depth)?.nested(POSTFIX)
                    ),
                    precedence: 9,
                })
            }
            Witness => format!("tq.witness({})", self.input(f, 0, depth)?.text),
            Defined | Image => {
                let method = if matches!(f.operation, Defined) {
                    "defined"
                } else {
                    "image"
                };
                format!("{}:{method}()", self.input(f, 0, depth)?.nested(POSTFIX))
            }
            Call { method: Method::Id, .. } => format!("{}.id", self.input(f, 0, depth)?.nested(POSTFIX)),
            Call { method: Method::IdType, .. } => format!("{}.type", self.input(f, 0, depth)?.nested(POSTFIX)),
            Call { method: Method::KeyOrEmpty, .. } => format!("{}.id.key",self.input(f,1,depth)?.nested(POSTFIX)),
            Call { method: Method::KeyTuple, .. } => {
                let origin = f.inputs.len().checked_sub(1).ok_or("missing key origin")?;
                format!("{}.id.key", self.input(f,origin,depth)?.nested(POSTFIX))
            }
            Call { method, arguments } => {
                let receiver = self.input(f, 0, depth)?.nested(POSTFIX);
                let mut args = Vec::new();
                if *method == Method::Literal {
                    args.push(self.input(f, 1, depth)?.text);
                }
                for arg in arguments {
                    if self.remaining == 0 {
                        self.truncated = true;
                        break;
                    }
                    args.push(self.argument(f, arg, depth)?);
                }
                let args = if matches!(arguments.as_slice(), [Argument::Table(_)]) {
                    args.join("")
                } else {
                    format!("({})", args.join(", "))
                };
                format!("{receiver}:{}{args}", method.name())
            }
            Case => {
                let receiver = self.input(f, 0, depth)?.nested(POSTFIX);
                let mut arms = Vec::new();
                for i in (1..f.inputs.len().saturating_sub(1)).step_by(2) {
                    if self.remaining == 0 {
                        self.truncated = true;
                        break;
                    }
                    let condition = self.input(f, i, depth)?.text;
                    let value = self.input(f, i + 1, depth)?.text;
                    arms.push(format!("{{{condition}, {value}}}"));
                }
                let default = self.input(f, f.inputs.len().saturating_sub(1), depth)?.text;
                arms.push(format!("default = {default}"));
                format!("{receiver}:case{{{}}}", arms.join(", "))
            }
            Product { named, fields } => {
                let mut parts = Vec::new();
                for field in fields {
                    if self.remaining == 0 {
                        self.truncated = true;
                        break;
                    }
                    let value = self.argument(f, &field.value, depth)?;
                    parts.push(match &field.name {
                        Some(name) => format!("{name} = {value}"),
                        None => value,
                    });
                }
                let parts = parts.join(", ");
                if *named {
                    format!("tq.tuple{{{parts}}}")
                } else {
                    format!("tq.tuple({parts})")
                }
            }
            OneOf | SetExpression { .. } => {
                let mut inputs = Vec::new();
                for i in 0..f.inputs.len() {
                    if self.remaining == 0 {
                        self.truncated = true;
                        break;
                    }
                    inputs.push(self.input(f, i, depth)?.nested(POSTFIX));
                }
                let SetExpression { operator, fields } = &f.operation else {
                    return Ok(Expression::atom(format!(
                        "tq.one_of{{{}}}",
                        inputs.join(", ")
                    )));
                };
                match operator {
                    SetOperator::Negate => format!("~{}", inputs.join("")),
                    SetOperator::NamedProduct => {
                        let parts = fields
                            .iter()
                            .zip(inputs)
                            .map(|(name, input)| format!("{name} = {input}"))
                            .collect::<Vec<_>>();
                        format!("tq.product{{{}}}", parts.join(", "))
                    }
                    SetOperator::Product => format!("tq.product({})", inputs.join(", ")),
                    SetOperator::PublicUnion | SetOperator::Intersection => {
                        let (op, precedence) = if *operator == SetOperator::PublicUnion {
                            (" | ", 4)
                        } else {
                            (" & ", 5)
                        };
                        return Ok(Expression {
                            text: inputs.join(op),
                            precedence,
                        });
                    }
                }
            }
            _ => return Ok(self.elide()),
        };
        Ok(Expression::atom(text))
    }
}

fn projection(name: &str) -> String {
    if name.parse::<usize>().is_ok() {
        format!("[{name}]")
    } else {
        format!(".{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::values::{Completed, Value};

    #[test]
    fn author_statement_is_verbatim_and_never_guesses_between_executions() {
        let place = DeclarationLocation {
            path: "factory.lua".into(),
            line: 2,
        };
        let body = "  Deal.total = amount\n    + 1  -- total";
        let source = format!("local function build()\n{body}\nend");
        let snippet = statement(&source, &place, None).unwrap();
        let tokens = typeql_protocol::lua::Tokens::parse(&source).unwrap();
        let field = tokens
            .token_at_start(source.find("total").unwrap())
            .unwrap();
        assert_eq!(statement(&source, &place, Some(field)).unwrap().code, body);
        assert!(statement(&source, &place, Some(0)).is_none());
        assert!(statement(&source, &place, Some(tokens.spans.len())).is_none());
        assert_eq!(snippet.code, body);
        assert_eq!(snippet.line, 2);
        assert_eq!(snippet.focus_line, 2);
        assert!(statement("-- comment\nA.f = a; B.f = b", &place, None).is_none());
        assert!(statement("A.f = a; B.f =\n  b", &place, None).is_none());
        assert!(statement("-- comment\nA.f = a\n  + 1; B.f = b", &place, None).is_none());
        assert!(statement("-- comment\nA.f =", &place, None).is_none());
    }

    #[test]
    fn author_statement_preserves_crlf_and_utf16_columns() {
        let place = DeclarationLocation {
            path: "factory.lua".into(),
            line: 3,
        };
        let body = "  --[[😀]] Deal.total = amount\r\n    + 1  -- учёт ₽";
        for ending in ["\r\n", ""] {
            let source = format!("-- отчёт\r\n{body}{ending}");
            let snippet = statement(&source, &place, None).unwrap();
            assert_eq!(snippet.code, body);
            assert_eq!(snippet.line, 2);
            assert_eq!(snippet.focus_line, 3);
            let (prefix, _) = snippet.code.split_once("Deal").unwrap();
            assert_eq!(prefix.encode_utf16().count(), 11);
        }
    }

    #[test]
    fn author_statement_budget_includes_indentation_and_trailing_comment() {
        let place = DeclarationLocation {
            path: "model.lua".into(),
            line: 1,
        };
        let prefix = "  A.f = a -- ";
        let full = format!("{prefix}{}", "x".repeat(MAX_BYTES - prefix.len()));
        assert_eq!(
            statement(&format!("{full}\r\n"), &place, None)
                .unwrap()
                .code,
            full
        );
        assert!(statement(&format!("{full}x\n"), &place, None).is_none());
    }

    #[test]
    fn repeated_anonymous_subexpressions_have_a_bounded_utf8_preview() {
        let store = Store::memory().unwrap();
        // The printer only needs recipes. No evaluator or source is available.
        let result = Completed::new(Value::Error("fixture".into()), StaticType::Error).unwrap();
        let put = |operation, inputs| {
            store
                .save_cell(CellFormula { operation, inputs }, result.clone())
                .unwrap()
        };
        let mut current = put(Operation::Literal("стоимость".into()), vec![]);
        for _ in 0..30 {
            current = put(
                Operation::Binary {
                    operator: Operator::Concat,
                    operands: [None, None],
                },
                vec![CellInput::Cell(current), CellInput::Cell(current)],
            );
        }
        let preview = render(&store, current, "example", FormulaView::Expanded, 1024)
            .unwrap()
            .unwrap();
        assert!(preview.truncated);
        assert!(preview.code.ends_with('…'));
        assert!(preview.code.len() <= 1024);
    }
}
