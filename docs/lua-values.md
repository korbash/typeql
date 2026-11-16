# Lua values and constant expressions

Where the Lua API expects a value or expression, a Lua number, string or boolean
is a constant expression. Its type is the exact singleton: `0` has type `{0}`,
`"usd"` has type `{"usd"}`, and `false` has type `{false}`. Zero, false and an
empty string are values, not missing arguments. Lua `nil` is the null fact in
expressions, arguments, branches and results. Calls preserve explicit nil operands,
including trailing ones. `T | nil` describes a nullable type, and `ns.x = nil`
exports an always-null metric. In named options, nil means the option is omitted;
a nil record field is absent. Reading an undeclared module global is an error.

```lua
local function usd(amount)
  return tq.tuple { amount = amount, currency = "usd" }
end
local report = project:derive {
  name = "Report",
  metrics = { id = Rows.id, price = usd(Rows.amount), fee = usd(0), active = false },
}
```

`tq.tuple` accepts named fields or two positional components, with constants,
expressions, or a mixture. A tuple of constants is a value without a row source.
`tq.pair`, result fields, assignments, conditional expressions and metric formulas
use the same value conversion. `tq.product` describes dimensions, so its inputs
remain dimensions; `tq.returns` declares a return dimension, not a value.

In a computed declaration, constants become constant functions on the input
dimension. The input is inferred from the other metrics. If none provides rows,
specify it on the declaration:

```lua
local fixed = project:derive {
  name = "Fixed",
  source = Rows,
  metrics = { price = usd(0), active = false },
}
project:metric(Rows, "fixed_fee", function() return 0 end)
```

Without a source, an all-constant `derive` reports that it needs a source
dimension. Constants do not select a physical table, generate rows, join sources,
or filter existing facts. A nullable source field does not make a constant null
or remove the row. A mixed tuple retains null in the affected component only.
A source on a declaration must agree with the source of its metric expressions.

The existing `metric:literal(value[, dimension])` and
`tq.literal(metric, value[, dimension])` remain supported. Use them when an
explicit anchor or a semantic type is required. A bare Lua string stays a string;
constant conversion does not parse dates or assign nominal entity types.
