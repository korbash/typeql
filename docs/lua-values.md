# Lua values and constant expressions

In a TypeQL expression, a Lua number, string or boolean denotes a constant
of its singleton type. Zero, the empty string and `false` are values.
An explicit `nil` operand denotes the null fact. The type `T | nil` allows
null. In a Lua options table, setting a field to `nil` removes it, so
`m:sum{by = nil}` computes a grand total.

## Constants on a dimension

The receiver supplies the domain for a constant formula. The following
module generates SQL against the two columns `ID` and `AMOUNT` of `ORDERS`.

```lua
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Order = tq.dimension()
local Order = shop.Order
Order:declare("id", tq.Integer, {inverse = true})
Order:declare("amount", tq.Number | nil)

Order.price = tq.tuple{amount = Order.amount, currency = "usd"}
Order.fixed_fee = 0
Order.active = false
Order.discount = nil
Order.pair = tq.tuple(Order.amount, nil)
Order.empty_note = tq.tuple{amount = Order.amount, note = Order.amount:literal(nil)}

local rows = Order:materialized_as{database = "DEFAULT", table = "ORDERS"}
rows.ID = Order.id
rows.AMOUNT = Order.amount
shop.Orders = rows
return Order
```

Every order has a zero fixed fee, a false `active` flag and a null discount.
Missing amounts leave these three results unchanged. `Order.active:defined()`
contains every order and `Order.discount:defined()` contains none. Compare
[defined inputs and distinct output values](dimensions-and-images.md#образ-метрики).

Assignment depends on the receiver. `Order.discount = nil` publishes a
formula. `shop.discount = nil` fails because a namespace assignment requires
an object. Reading an undeclared module global also fails.

## Missing components and missing arguments

| Expression | Result |
| --- | --- |
| `tq.tuple(Order.amount, nil)` | A pair. The trailing argument occupies position 2 even though its value is null. |
| `tq.tuple{amount = Order.amount, note = nil}` | Lua removes `note` before calling TypeQL. |
| `tq.tuple{amount = Order.amount, note = Order.amount:literal(nil)}` | A tuple with both roles. `note` always has value null. |
| `Order.amount:is()` | Tests whether the amount is null. |
| `Order.amount:is_not()` | Tests whether the amount is present. |

Comparing an expression to literal `nil` with `:eq(nil)` is an error.
Use a TypeQL predicate for row-dependent choices, such as
`Order.amount:is_not():choose(Order.amount, 0)`. Lua branches and logical
operators cannot inspect symbolic results. See
[Lua execution rules](semantics.md#33-условия-typeql-и-выполнение-lua).

Both named and positional tuples accept expressions and constants. A tuple
remains present even when all its components are null. For an order with
no amount, `pair` displays as `[null,null]` and `empty_note` displays as
`{"amount":null,"note":null}`. A tuple of constants needs no row source.
To enumerate combinations of sets, use `tq.product`.

Use `metric:literal(value[, dimension])` to anchor a constant to an
expression or supply a semantic type. A bare string stays a string.
See [built-in types and time](builtin_dimensions.md) for typed literals
and [display rules](semantics.md#формула-показа-_value) for result columns.
