# Lua values and constant expressions

Where TypeQL expects an expression, a Lua number, string or boolean denotes a
constant of its singleton type. Zero, the empty string and false are values.
An explicit `nil` operand denotes the null fact, including a trailing argument
in a positional call. `T | nil` is a nullable type. In a Lua options table a
field set to nil is absent, so `m:sum{by = nil}` computes a grand total.
Reading an undeclared module global is an error.

```lua
local tq = require("typeql")
local shop = tq.use("shop")
tq.set_default_namespace(shop)
shop.Order = tq.dimension()
local Order = shop.Order
Order:declare("amount", tq.Number | nil)

Order.price = tq.tuple{amount = Order.amount, currency = "usd"}
Order.fixed_fee = 0
Order.active = false
Order.discount = nil
return Order
```

The receiver supplies the domain for a constant formula. Here every order has
a zero fixed fee and a null discount, including orders whose amount is null.
`shop.discount = nil` is an error because a namespace assignment requires an
object. Returning `Order` shows its facts even when a metric returns null.

Use `tq.tuple(a, b)` for a positional pair and `tq.tuple{x = a, y = b}` for
named components. Both accept expressions and constants. A null result of a
component expression leaves the other components intact. A tuple of constants
needs no row source. Assigning it to a receiver gives the resulting metric its
domain. `tq.product` takes dimensions and constructs their Cartesian product.

Use `metric:literal(value[, dimension])` for an explicit anchor or semantic
type. A bare string stays a string. See the [language semantics](semantics.md)
for null propagation, publication and report columns.
