//! Order the complete population once, including all physical parts. Select
//! the row before projecting its payload so nulls and compound facts survive.
use super::*;
use crate::formula::{Operator, Window};
use crate::sql::relation::{Clause, From, Query, Select};

pub(super) struct Selection {
    value: Value,
    group: PhysicalType,
    n: u64,
}

impl Planner<'_> {
    pub(in crate::sql::planner) fn stage_value(&self, index: usize, sql: Sql) -> Value {
        match &self.stages[index].selection {
            Some(selection) => crate::sql::planner::layout::reshaped(&selection.value, sql),
            None => Value::plain(sql),
        }
    }

    pub(super) fn first_stage(
        &mut self,
        formula: &CellFormula,
        input: &Source,
        input_key: StageInput,
        node: &crate::sql::planner::values::Node,
    ) -> Result<(usize, usize)> {
        let ExpressionKind::First {
            metric,
            order_by,
            group_key,
            metric_source,
            n,
        } = &node.kind
        else {
            return defect("ordered selection without a first expression");
        };
        let (scope, group, mut union) =
            self.stage_input(formula, input, group_key.as_ref(), false, &input_key)?;
        let source = source::resolve(metric_source, formula, self.fetch())?;
        let identity = self.stage_identity(source.address(), scope.rows, union.as_mut())?;
        let partition = group.as_ref().map(|g| self.write_key(g)).transpose()?;
        // A left lookup on Unit preserves the caller even on empty input.
        let group = group.unwrap_or_else(|| Value::plain(Sql::bool(true)));
        let group_type = group.sql.physical();
        let name = self.cte_name("first");
        let index = self.stages.len();
        self.stages.push(Stage {
            scope,
            group: Some(group),
            group_cell: None,
            identity: None,
            columns: Vec::new(),
            column_positions: Default::default(),
            name,
            union,
            input: input_key,
            grouped: false,
            selection: None,
        });
        let mut order = Vec::with_capacity(order_by.len() + 1);
        for expr in order_by {
            let key = self.stage_operand(index, formula, expr)?;
            order.push(Sql::value(ValueOp::Order { nulls_last: true }, [key.sql]));
        }
        // Break ties on the source fact, never the projected reference.
        // The layout expands the concrete type and all typed key components.
        let id = self.write_key(&identity)?;
        order.push(Sql::value(ValueOp::Order { nulls_last: true }, [id]));
        let row_number = Sql::window(
            Some(Window::RowNumber),
            Vec::new(),
            partition.into_iter().collect(),
            order,
            false,
        );
        let value = self.stage_operand(index, formula, metric)?;
        let stored = self.write_key(&value)?;
        let stage = &mut self.stages[index];
        stage.columns = vec![stored, Sql::value(ValueOp::WindowResult, [row_number])];
        stage.selection = Some(Selection {
            value,
            group: group_type,
            n: *n,
        });
        Ok((index, 0))
    }

    pub(super) fn selected_rows(&mut self, ranked: Query, selection: Selection) -> Query {
        let relation = self.name_cte(&ranked, "ranked");
        let alias = "r";
        let mut select = Select::new(vec![
            Sql::column(alias, "value", selection.group, true).aliased("value"),
            Sql::column(alias, "__value_1", selection.value.sql.physical(), true)
                .aliased("__value_1"),
        ]);
        select.from = Some(From::aliased(relation, alias));
        select.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::Equal,
            Sql::column(alias, "__value_2", PhysicalType::Int, false),
            Sql::int(selection.n),
            false,
        )]));
        select.query()
    }
}
