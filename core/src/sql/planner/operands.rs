//! Where the operands of an expression node are read (docs/sql-generation.md
//! §4.1, §7 p. 0). The demand pass (`conditions::walk`) and the translation
//! (`values::node_value`) both dispatch on this one classification, so a new
//! kind of node is placed here once, and neither mode can treat it as
//! pointwise by default.
use super::values::Node;
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::Source;
use crate::semantic_plan::Expr;

/// The rows each operand of a node is read on.
pub(super) enum Reads<'a> {
    /// Every operand is read on the current rows.
    Pointwise(Vec<&'a Expr>),
    /// A declared property of the population `plan`, read on the current fact.
    Field { plan: &'a Source, name: &'a str },
    /// An aggregate inside its measure: the operands are read on the rows of
    /// the stage input.
    Measure { name: crate::formula::Aggregate, metric: &'a Expr, group_key: Option<&'a Expr> },
    /// The ordered selection of a group, read on the rows of its stage input.
    First { metric: &'a Expr, group_key: Option<&'a Expr>, order_by: &'a [Expr] },
    /// A window over its population (`None`: unknown) computed on the rows of
    /// its stage. `operands` are the metric, arguments, partition and order
    /// keys in declaration order (`row_number` skips the metric). The
    /// demand pass names them by this position; the translation
    /// (`Planner::window`) reads the fields of the node itself.
    Window { population: Option<&'a Source>, partition_by: &'a [Expr], operands: Vec<&'a Expr> },
    /// `probe` and `other` on the current rows; `ranked` and `by` on the rows
    /// of `input`.
    Top { probe: &'a Expr, other: &'a Expr, ranked: &'a Expr, by: &'a Expr, input: Option<&'a Source> },
    /// `probe` on the current rows, `candidate` on the rows of `candidates`.
    InQuery { probe: &'a Expr, candidate: &'a Expr, candidates: &'a Source },
}

pub(super) fn reads(node: &Node) -> Reads<'_> {
    match &node.kind {
        ExpressionKind::Field { plan, name } => Reads::Field { plan, name },
        ExpressionKind::Aggregate { name, metric, group_key, .. } => {
            Reads::Measure { name: *name, metric, group_key: group_key.as_ref() }
        }
        ExpressionKind::First { metric, group_key, order_by, .. } => {
            Reads::First { metric, group_key: group_key.as_ref(), order_by }
        }
        ExpressionKind::Window { metric, arguments, partition_by, order_by, .. } => Reads::Window {
            population: node.meta.source_type.as_ref(),
            partition_by,
            operands: std::iter::once(metric).chain(arguments).chain(partition_by).chain(order_by).collect(),
        },
        ExpressionKind::Top { value, by, other, input_source, .. } => {
            Reads::Top { probe: value, other, ranked: value, by, input: input_source.as_ref() }
        }
        ExpressionKind::InQuery { value, candidate, candidate_source } => {
            Reads::InQuery { probe: value, candidate, candidates: candidate_source }
        }
        ExpressionKind::Literal { .. }
        | ExpressionKind::Null {}
        | ExpressionKind::Unit {}
        | ExpressionKind::Parameter { .. } => Reads::Pointwise(Vec::new()),
        ExpressionKind::Binary { left, right, .. }
        | ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::Boolean { left, right, .. } => Reads::Pointwise(vec![left, right]),
        ExpressionKind::Unary { operand, .. } | ExpressionKind::NullCheck { value: operand } => {
            Reads::Pointwise(vec![operand])
        }
        ExpressionKind::Call { arguments, .. } | ExpressionKind::Coalesce { arguments } => {
            Reads::Pointwise(arguments.iter().collect())
        }
        ExpressionKind::Case { branches, default } => Reads::Pointwise(
            branches.iter().flat_map(|branch| [&branch.when, &branch.then_value]).chain([default]).collect(),
        ),
        ExpressionKind::In { value, candidates } => Reads::Pointwise(std::iter::once(value).chain(candidates).collect()),
        ExpressionKind::RangeContains { parameter, value } => Reads::Pointwise(vec![parameter, value]),
    }
}
